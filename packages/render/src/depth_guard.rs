//! Load-time DOM-depth guard.
//!
//! WHY: both the upstream layout pass and aris's own JS bind walk recurse once
//! per nesting level, and the first of them to overflow is blitz-dom/taffy's
//! block-layout recursion inside `BaseDocument::resolve` — measured (spike
//! `spike-deepdom-locate`, #198 R3) to hit the 8 MiB main-thread stack at
//! nesting depth ~2875 in release and ~700 in dev, with the three-frame cycle
//! `taffy::compute::block::compute_inner → compute_block_layout →
//! blitz_dom::LayoutPassState::compute_child_layout_internal`. Parse
//! (html5ever, iterative) and document drop (flat arena) survive ≥16000.
//!
//! A depth-D document therefore cannot be laid out safely, and a stack
//! overflow kills the whole process — there is no recoverable failure. This
//! module measures the tree's maximum root-to-leaf depth ITERATIVELY (the one
//! walk that must stay stack-safe is the guard itself) and every load funnel
//! consults it before the first `resolve`/bind. Over the bound the host gets
//! an explicit error (or an error page) instead of a dead process.
//!
//! The default bound (512) sits below the smallest measured overflow
//! threshold (dev, ~700) with margin. It is NOT far above every legal page:
//! legitimate but deeply nested markup is reachable (a 300-level nested list
//! measures dom_depth ~606 and is REJECTED at the default; 253 levels is the
//! practical ceiling). Raise it for such content.
//!
//! `ARIS_MAX_DOM_DEPTH` overrides the bound, clamped to 64..=2048. HONEST
//! LIMIT: 2048 is below the RELEASE overflow threshold (~2875) but ABOVE the
//! DEV threshold (~700) — in a dev build, raising the override that high turns
//! the guard into a crash switch again (`ARIS_MAX_DOM_DEPTH=2048` on a
//! depth-1000 document aborts with a stack overflow; measured). The override
//! is meant for release-shaped deployments; dev builds should stay at the
//! default.

/// Iterative max root-to-leaf node depth of the document's node arena.
///
/// The document node counts as level 1; each child edge adds one. For the
/// spike fixture (`<body>` > N nested `<div>` > text leaf) this is N + 4
/// (document > html > body > N divs > text).
pub fn dom_depth(doc: &blitz_dom::BaseDocument) -> usize {
    let mut max = 0usize;
    // Explicit stack: this walk must not itself overflow on the trees it is
    // measuring, so no recursion here, deliberately.
    let mut stack = vec![(doc.root_node().id, 1usize)];
    while let Some((node_id, depth)) = stack.pop() {
        if depth > max {
            max = depth;
        }
        if let Some(node) = doc.get_node(node_id) {
            for &child in node.children.iter() {
                stack.push((child, depth + 1));
            }
        }
    }
    max
}

/// The configured maximum nesting depth (const default, env-overridable).
pub fn max_dom_depth() -> usize {
    const DEFAULT_MAX_DOM_DEPTH: usize = 512;
    match std::env::var("ARIS_MAX_DOM_DEPTH") {
        Ok(raw) => raw
            .trim()
            .parse::<usize>()
            .map(|v| v.clamp(64, 2048))
            .unwrap_or(DEFAULT_MAX_DOM_DEPTH),
        Err(_) => DEFAULT_MAX_DOM_DEPTH,
    }
}

/// `Some(depth)` when the document exceeds the configured bound, `None` when
/// it is safe to hand to `resolve`/bind. Call this after parse and BEFORE the
/// first `resolve` — everything downstream of the guard (layout recursion,
/// JS populate walk) recurses per level and crashes the process past the
/// thresholds above.
pub fn over_depth_bound(doc: &blitz_dom::BaseDocument) -> Option<usize> {
    let depth = dom_depth(doc);
    (depth > max_dom_depth()).then_some(depth)
}

#[cfg(test)]
mod tests {
    use super::*;
    use blitz_dom::DocumentConfig;
    use blitz_html::HtmlDocument;

    fn chain_doc(depth: usize) -> HtmlDocument {
        let mut html = String::from("<!DOCTYPE html><html><body>");
        for _ in 0..depth {
            html.push_str("<div>");
        }
        html.push_str("leaf");
        for _ in 0..depth {
            html.push_str("</div>");
        }
        html.push_str("</body></html>");
        HtmlDocument::from_html(&html, DocumentConfig::default())
    }

    #[test]
    fn dom_depth_counts_a_shallow_chain_exactly() {
        // document(1) > html(2) > body(3) > div..div(3+6=9) > text(10)
        let doc = chain_doc(6);
        assert_eq!(dom_depth(&doc), 10);
    }

    /// The env override's clamp matrix (round-2 S2 of #208: the clamp had no
    /// coverage at all — removing it left every test green). Rows:
    /// unset=512, 0/1/63 -> 64, 64 -> 64, 100 -> 100, 2048 -> 2048,
    /// 2049/100000 -> 2048, non-numeric -> 512, " 300 " -> 300.
    #[test]
    fn the_env_override_is_clamped_to_the_safe_window() {
        // Serialise env mutation across this module's tests.
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());

        let rows: [(&str, Option<usize>); 12] = [
            ("", Some(512)), // unset -> default
            ("0", Some(64)), // below the window -> floor
            ("1", Some(64)),
            ("63", Some(64)),
            ("64", Some(64)),     // floor edge
            ("100", Some(100)),   // inside the window, unchanged
            ("2048", Some(2048)), // ceiling edge
            ("2049", Some(2048)), // above the window -> ceiling
            ("100000", Some(2048)),
            ("abc", Some(512)), // unparseable -> default
            ("-5", Some(512)),
            (" 300 ", Some(300)), // trimmed, inside the window
        ];
        for (raw, want) in rows {
            if raw.is_empty() {
                // SAFETY: the module-wide LOCK serialises these mutations and
                // no other thread reads this variable concurrently.
                unsafe { std::env::remove_var("ARIS_MAX_DOM_DEPTH") };
            } else {
                // SAFETY: see above.
                unsafe { std::env::set_var("ARIS_MAX_DOM_DEPTH", raw) };
            }
            assert_eq!(
                max_dom_depth(),
                want.expect("all rows carry an expectation"),
                "ARIS_MAX_DOM_DEPTH={raw:?} must resolve to the clamped value"
            );
        }
        // SAFETY: see above.
        unsafe { std::env::remove_var("ARIS_MAX_DOM_DEPTH") };
    }

    #[test]
    fn dom_depth_is_iterative_and_survives_far_past_the_bound() {
        // 20000 nested divs: the guard itself must not overflow where the
        // layout pass would (measured dev crash at ~700).
        let doc = chain_doc(20000);
        assert_eq!(dom_depth(&doc), 20004);
    }

    #[test]
    fn over_depth_bound_flags_just_past_the_default_bound() {
        let doc = chain_doc(600); // depth 604 > 512
        let flagged = over_depth_bound(&doc);
        assert_eq!(flagged, Some(604));
    }

    #[test]
    fn over_depth_bound_passes_a_realistic_page() {
        let doc = chain_doc(100); // depth 103 ≤ 512
        assert_eq!(over_depth_bound(&doc), None);
    }
}
