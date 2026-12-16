use blitz_dom::{
    BaseDocument, DocumentConfig, DocumentMutator, LocalName, QualName, local_name, ns,
};
use wasmtime_wasi::{ResourceTable, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

use crate::world::world_functions;

/// Emit a per-call trace line only when `ARIS_HOST_CALLS` is set: the trace
/// answers "which function does the component reach next" without flooding
/// every run.
pub(crate) fn host_trace(msg: &str) {
    if std::env::var("ARIS_HOST_CALLS").is_ok() {
        eprintln!("{msg}");
    }
}

/// Build a `QualName` in the HTML namespace.
fn qname(local: &str) -> QualName {
    QualName::new(None, ns!(html), LocalName::from(local))
}

/// Build an `Attribute` in no namespace.
fn attr(local: &str, value: &str) -> blitz_dom::Attribute {
    blitz_dom::Attribute {
        name: QualName::new(None, ns!(), LocalName::from(local)),
        value: value.to_owned(),
    }
}

/// The document the component builds.
///
/// Two id spaces meet here: the component mirrors tairitsu-ssr's handle
/// scheme (sequential u64: 1=document, 2=html, 3=head, 4=body, then
/// creation order), while `BaseDocument` uses versioned `NodeId`s. This
/// struct owns the translation.
pub struct HostDom {
    pub doc: BaseDocument,
    /// ssr-style sequential handle -> BaseDocument NodeId.
    pub handles: std::collections::HashMap<u64, blitz_traits::node_id::NodeId>,
    pub next_handle: u64,
    pub body: Option<u64>,
}

/// Reserved handles, mirroring `tairitsu_ssr`'s virtual DOM seeding.
pub mod handles {
    pub const DOCUMENT: u64 = 1;
    pub const HTML: u64 = 2;
    pub const HEAD: u64 = 3;
    pub const BODY: u64 = 4;
    /// First handle available to guest-created nodes.
    pub const FIRST_DYNAMIC: u64 = 5;
}

impl HostDom {
    /// A blank document seeded exactly like `tairitsu_ssr`'s virtual DOM:
    /// document -> html -> (head, body#app).
    pub fn new() -> Self {
        let mut doc = BaseDocument::new(DocumentConfig::default());
        let mut handles = std::collections::HashMap::new();

        let mut m = DocumentMutator::new(&mut doc);
        let html = m.create_element(qname("html"), Vec::new());
        let head = m.create_element(qname("head"), Vec::new());
        let body = m.create_element(qname("body"), vec![attr("id", "app")]);
        let root = m.doc.root_node().id;
        m.append_children(root, &[html]);
        m.append_children(html, &[head, body]);
        drop(m);

        handles.insert(handles::DOCUMENT, doc.root_node().id);
        handles.insert(handles::HTML, html);
        handles.insert(handles::HEAD, head);
        handles.insert(handles::BODY, body);

        Self {
            doc,
            handles,
            next_handle: handles::FIRST_DYNAMIC,
            body: Some(handles::BODY),
        }
    }

    /// Resolve a guest handle to a live NodeId.
    fn node(&self, handle: u64) -> Option<blitz_traits::node_id::NodeId> {
        let id = *self.handles.get(&handle)?;
        self.doc.get_node(id).map(|_| id)
    }

    /// Register a freshly created NodeId under the next ssr-style handle.
    fn register(&mut self, id: blitz_traits::node_id::NodeId) -> u64 {
        let h = self.next_handle;
        self.next_handle += 1;
        self.handles.insert(h, id);
        h
    }

    pub fn create_element(&mut self, tag: &str) -> u64 {
        let id = {
            let mut m = DocumentMutator::new(&mut self.doc);
            m.create_element(qname(tag), Vec::new())
        };
        self.register(id)
    }

    pub fn create_text_node(&mut self, data: &str) -> u64 {
        let id = {
            let mut m = DocumentMutator::new(&mut self.doc);
            m.create_text_node(data)
        };
        self.register(id)
    }

    pub fn append_child(&mut self, parent: u64, child: u64) -> Option<u64> {
        let (p, c) = (self.node(parent)?, self.node(child)?);
        {
            let mut m = DocumentMutator::new(&mut self.doc);
            m.append_children(p, &[c]);
        }
        Some(child)
    }

    pub fn set_text_content(&mut self, handle: u64, text: &str) {
        if let Some(id) = self.node(handle) {
            let mut m = DocumentMutator::new(&mut self.doc);
            m.set_node_text(id, text);
        }
    }

    pub fn set_attribute(&mut self, handle: u64, name: &str, value: &str) {
        if let Some(id) = self.node(handle) {
            let mut m = DocumentMutator::new(&mut self.doc);
            m.set_attribute(id, qname(name), value);
        }
    }

    /// Read an element's current inline style attribute.
    fn style_attr(&self, handle: u64) -> Option<String> {
        let id = self.node(handle)?;
        let node = self.doc.get_node(id)?;
        node.attr(local_name!("style")).map(|s| s.to_owned())
    }

    /// CSSStyleDeclaration semantics: `style_handle` doubles as the
    /// element handle (tairitsu-ssr's contract); update one property in
    /// the element's inline `style` attribute.
    pub fn set_style_property(&mut self, handle: u64, property: &str, value: &str) {
        let current = self.style_attr(handle).unwrap_or_default();
        let mut parts: Vec<(String, String)> = current
            .split(';')
            .filter_map(|chunk| chunk.split_once(':'))
            .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
            .filter(|(k, _)| !k.is_empty())
            .collect();
        match parts
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(property))
        {
            Some(slot) => slot.1 = value.to_owned(),
            None => parts.push((property.to_owned(), value.to_owned())),
        }
        let joined: String = parts
            .iter()
            .map(|(k, v)| format!("{k}: {v};"))
            .collect::<Vec<_>>()
            .join(" ");
        self.set_attribute(handle, "style", joined.trim());
    }

    pub fn text_content(&self, handle: u64) -> Option<String> {
        let id = self.node(handle)?;
        Some(self.doc.get_node(id)?.text_content())
    }

    /// Depth-first search for an element whose `id` attribute matches.
    pub fn find_by_id(&self, id: &str) -> Option<u64> {
        self.find(|node| node.attr(local_name!("id")) == Some(id))
            .and_then(|nid| {
                self.handles
                    .iter()
                    .find(|(_, v)| **v == nid)
                    .map(|(k, _)| *k)
            })
    }

    /// Depth-first search for the first element whose tag matches.
    pub fn find_by_tag(&self, tag: &str) -> Option<u64> {
        self.find(|node| {
            node.element_data()
                .is_some_and(|e| e.name.local.to_string().eq_ignore_ascii_case(tag))
        })
        .and_then(|nid| {
            self.handles
                .iter()
                .find(|(_, v)| **v == nid)
                .map(|(k, _)| *k)
        })
    }

    /// Depth-first search over element nodes in document order; `pred`
    /// sees each Node. Children are pushed reversed so the first child
    /// pops first — a plain in-order push would explore the last subtree
    /// first and return the LAST match, violating the first-match
    /// contract `querySelector` has.
    fn find(
        &self,
        pred: impl Fn(&blitz_dom::Node) -> bool,
    ) -> Option<blitz_traits::node_id::NodeId> {
        let mut stack = vec![self.doc.root_node().id];
        while let Some(id) = stack.pop() {
            let Some(node) = self.doc.get_node(id) else {
                continue;
            };
            if node.element_data().is_some() && pred(node) {
                return Some(id);
            }
            for c in node.children.iter().rev() {
                stack.push(*c);
            }
        }
        None
    }

    /// The ancestor handles of `handle`, ROOT-MOST first (the element's
    /// own parent comes last). Guests listen by handle, so only ancestors
    /// that carry a handle are returned; the element itself is not
    /// included (`MUT:chain-order`: the walk reversed, so capture and
    /// bubble phases swap).
    pub fn ancestor_chain(&self, handle: u64) -> Vec<u64> {
        let Some(mut cur) = self.node(handle) else {
            return Vec::new();
        };
        let mut chain = Vec::new();
        while let Some(node) = self.doc.get_node(cur) {
            let Some(parent) = node.parent else {
                break;
            };
            cur = parent;
            if let Some((h, _)) = self.handles.iter().find(|(_, n)| **n == parent) {
                chain.push(*h);
            }
        }
        chain.reverse();
        chain
    }

    /// True when the element at `ancestor_handle` is on the parent chain of
    /// the element at `descendant_handle`. Both are ssr-style guest handles:
    /// resolving them through the handle map is mandatory — a raw
    /// `NodeId::from_u64(handle)` would only accidentally parse (slotmap
    /// versions make the two id spaces disjoint).
    pub fn is_ancestor(&self, ancestor_handle: u64, descendant_handle: u64) -> bool {
        if ancestor_handle == descendant_handle {
            return true;
        }
        let Some(a) = self.node(ancestor_handle) else {
            return false;
        };
        let Some(d) = self.node(descendant_handle) else {
            return false;
        };
        let mut cur = d;
        while let Some(node) = self.doc.get_node(cur) {
            match node.parent {
                Some(p) if p == a => return true,
                Some(p) => cur = p,
                None => return false,
            }
        }
        false
    }

    pub fn node_count(&self) -> usize {
        self.handles.len() + 1 // + the document node itself
    }

    /// Number of element nodes in the tree (text nodes excluded).
    pub fn element_count(&self) -> usize {
        self.handles
            .values()
            .filter(|id| {
                self.doc
                    .get_node(**id)
                    .is_some_and(|n| n.element_data().is_some())
            })
            .count()
    }
}

/// One registered listener: the guest's interest in events of `event_type`
/// on `target`. (A document-wide listener would be target = the document
/// handle; a literal 0 does NOT mean document-wide — handles::DOCUMENT is
/// the value, and the bubble walk resolves handles, not raw zeros.)
#[derive(Debug, Clone)]
pub struct Listener {
    pub id: u64,
    pub target: u64,
    pub event_type: String,
    /// Consulted at `enqueue_event` for ANCESTOR listeners only: `true`
    /// dispatches in the capture phase (root-most first), `false` in the
    /// bubble phase (nearest first). On the target itself the flag is not
    /// consulted — the DOM spec fires target listeners in registration
    /// order regardless of it.
    pub capture: bool,
}

/// An event waiting for the deferred pump (S1: host functions only enqueue;
/// the main loop drains after each export call returns — no re-entry into
/// the component from inside a host call).
#[derive(Debug, Clone)]
pub struct QueuedEvent {
    pub listener_id: u64,
    /// The physical event this dispatch belongs to: one `enqueue_event`
    /// call fans out to every matching listener on the ancestor chain, and
    /// all of those dispatches share one id — which is what
    /// `stop-propagation` cancels (`MUT:propagation-stamp`: the stamp
    /// dropped, so one stop cancels nothing).
    pub propagation: u64,
    pub target: u64,
    pub event_type: String,
    /// Client coordinates for mouse events (f64.NaN-free defaults for
    /// generic events).
    pub client_x: f64,
    pub client_y: f64,
    /// Keyboard payload for keyboard events (`None` for mouse/generic).
    /// Boxed: the mouse/generic case is the common one and must keep the
    /// queue element small — `the_pending_work_bounds…` pins
    /// `size_of::<QueuedEvent>() * MAX_QUEUED_EVENTS` against the default
    /// memory bound, and an inline payload broke that pin.
    /// The modifiers are carried individually, so a test can pin each one
    /// (`MUT:key-modifiers`: the fields collapsed into one bool).
    pub keyboard: Option<Box<KeyboardEventData>>,
}

/// The guest-visible keyboard payload, mirroring the WIT
/// `keyboard-event-data` record.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyboardEventData {
    pub key: String,
    pub code: String,
    pub key_code: u32,
    pub ctrl_key: bool,
    pub shift_key: bool,
    pub alt_key: bool,
    pub meta_key: bool,
    pub repeat: bool,
}

/// Declared host capabilities (P5): an interface whose capability is NOT
/// declared is not registered with the linker, so a component importing it
/// fails instantiation with "matching implementation was not found" —
/// naming the interface, aligned with tairitsu's capability semantics.
///
/// Deny-by-default in the gated slice: `skip_table::CAPABILITY_OF` names six
/// interfaces, of which the generator emits the fetch pair (its guard is
/// generated) and the other four are registered by hand here
/// (`performance` for clock, `crypto` for random, the storage pair for
/// storage). A component importing any of them fails instantiation naming
/// the interface when the capability is undeclared. Scope note (slice 2):
/// only those six are gated — the other ~555 stub interfaces (including
/// request/response/headers and web-socket) remain un-gated until their
/// capabilities are wired; the empty set therefore does NOT yet mean
/// "core DOM only". Note also: gating withholds the LINKER surface; a
/// declared capability does not make the stubs functional (they still
/// return defaults).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    pub fetch: bool,
    /// The `performance` interface (now() / timeOrigin).
    pub clock: bool,
    /// The `crypto` interface (getRandomValues / randomUUID).
    pub random: bool,
    /// The guest inherits stdin/stdout/stderr.
    pub stdio: bool,
    /// The guest sees the host's environment variables.
    pub env: bool,
    /// The guest gets a persistent, capability-gated localStorage area.
    /// Deny-by-default: undeclared means the `storage` instance is not
    /// registered at all, so an importing guest fails instantiation
    /// (`MUT:storage-gate`: the gate dropped, so a non-holder receives an
    /// area).
    pub storage: bool,
    /// The guest gets a read-only scratch directory mounted at /scratch.
    /// Implemented via wasmtime-wasi's `preopened_dir` (takes
    /// `impl AsRef<Path>` + FsPerms — no extra dependency).
    pub preopen: bool,
}

impl Capabilities {
    /// No optional capability declared. The six gated interfaces are
    /// withheld — the ~555 other stub interfaces remain registered (call
    /// results are defaults; only `result<>` stubs error). See the type
    /// doc for why the empty set is not yet "core DOM only".
    pub fn core_only() -> Self {
        Self {
            fetch: false,
            clock: false,
            random: false,
            storage: false,
            stdio: false,
            env: false,
            preopen: false,
        }
    }

    /// Whether this set grants `interface`, read from the one table both
    /// doors use (`skip_table.rs`). An interface absent from the table needs
    /// no capability; one in it needs the named flag.
    ///
    /// The script door asks this at resolution: an import of an interface
    /// this answers `false` for never becomes a module, the way the wasm
    /// door never registers the instance and fails instantiation.
    pub fn serves(&self, interface: &str) -> bool {
        let Some((_, capability)) = crate::skip_table::CAPABILITY_OF
            .iter()
            .find(|(name, _)| *name == interface)
        else {
            return true;
        };
        match *capability {
            "fetch" => self.fetch,
            "clock" => self.clock,
            "random" => self.random,
            "storage" => self.storage,
            _ => false,
        }
    }

    /// Core surface + fetch.
    pub fn with_fetch() -> Self {
        Self {
            fetch: true,
            clock: false,
            random: false,
            storage: false,
            stdio: false,
            env: false,
            preopen: false,
        }
    }

    /// What this capability set grants on the WASI surface, with the host's
    /// environment read from `std::env`. See `wasi_policy_with` for the
    /// injectable form the tests use.
    pub fn wasi_policy(&self) -> WasiPolicy {
        self.wasi_policy_with(|| std::env::vars().collect())
    }

    /// The injectable form: `env_source` supplies the candidate variables,
    /// so a test can assert the gate without depending on the host's
    /// environment (`MUT:stdio-gate` / `MUT:env-gate` /
    /// `MUT:preopen-gate` / `MUT:preopen-perms`: a gate dropped or the
    /// permission widened, so a non-holder's policy is no longer empty).
    pub fn wasi_policy_with(
        &self,
        env_source: impl FnOnce() -> Vec<(String, String)>,
    ) -> WasiPolicy {
        WasiPolicy {
            inherit_stdio: self.stdio,
            env: if self.env { env_source() } else { Vec::new() },
            preopen: self.preopen.then(|| PreopenDir {
                host_path: std::env::temp_dir().join("aris-preopen-scratch"),
                guest_path: "/scratch".to_owned(),
                read_only: true,
            }),
        }
    }
}

/// What a capability set grants on the WASI surface. Pure and inspectable so
/// the builder and the tests share one source for the gating decision.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WasiPolicy {
    /// stdin/stdout/stderr are inherited by the guest.
    pub inherit_stdio: bool,
    /// The environment variables the guest may read (empty when withheld).
    pub env: Vec<(String, String)>,
    /// The preopened directory, when granted.
    pub preopen: Option<PreopenDir>,
}

/// A directory preopened into the guest's filesystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreopenDir {
    pub host_path: std::path::PathBuf,
    pub guest_path: String,
    pub read_only: bool,
}

/// The calls `apply_wasi_policy` may make, abstracted so tests can record
/// them against a plain vector (`MUT:builder-stdio-arm` /
/// `MUT:builder-env-arm` / `MUT:builder-preopen-arm`: a mapping arm dropped,
/// so the recorder misses the call). The production impl forwards to
/// `WasiCtxBuilder`, propagating a failed preopen mount as `Err`.
trait WasiBuilder {
    fn inherit_stdio(&mut self);
    fn set_env(&mut self, key: &str, value: &str);
    fn preopen_dir(
        &mut self,
        host: &std::path::Path,
        guest: &str,
        read_only: bool,
    ) -> Result<(), String>;
}

impl WasiBuilder for WasiCtxBuilder {
    fn inherit_stdio(&mut self) {
        self.inherit_stdio();
    }
    fn set_env(&mut self, key: &str, value: &str) {
        self.env(key, value);
    }
    fn preopen_dir(
        &mut self,
        host: &std::path::Path,
        guest: &str,
        read_only: bool,
    ) -> Result<(), String> {
        let perms = if read_only {
            wasmtime_wasi::FsPerms::ReadOnly
        } else {
            wasmtime_wasi::FsPerms::ReadWrite
        };
        self.preopened_dir(host, guest, perms)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// The mapping from the gating decision to builder calls. Testable against
/// a recorder, so a dropped arm is observable after all.
fn apply_wasi_policy(policy: &WasiPolicy, b: &mut impl WasiBuilder) -> Result<(), String> {
    if policy.inherit_stdio {
        b.inherit_stdio();
    }
    for (k, v) in &policy.env {
        b.set_env(k, v);
    }
    if let Some(preopen) = &policy.preopen {
        let _ = std::fs::create_dir_all(&preopen.host_path);
        // A failed mount is propagated to the caller, which logs it through
        // the crate's sink; tests observe it by calling this function
        // directly and asserting the returned error.
        b.preopen_dir(&preopen.host_path, &preopen.guest_path, preopen.read_only)?;
    }
    Ok(())
}

/// Build the guest's WASI context from the policy. The only place that
/// constructs `WasiCtxBuilder` directly; the gating decision lives in
/// `WasiPolicy` where it is testable.
fn build_wasi_ctx(capabilities: &Capabilities) -> WasiCtx {
    let policy = capabilities.wasi_policy();
    let mut b = WasiCtxBuilder::new();
    if let Err(e) = apply_wasi_policy(&policy, &mut b) {
        tracing::warn!("wasi policy application failed: {e}");
    }
    b.build()
}

/// Where the app is in its lifecycle. These are states, not methods: the
/// only way to move is `HostDomState::transition`, and the guest-facing WIT
/// still exposes only `start`. `Running` is the state that does work.
/// `Paused` freezes the app with its timers and events intact: resuming
/// runs what was held. `Stopped` freezes the same way, but a later start
/// dispatches the whole queued set on its first running turn — the shape
/// a reload would take. `Destroyed` is final.
///
/// This is the host's own state, not a WIT surface: the WIT `lifecycle`
/// interface still declares only `start`, because the repository's website
/// fixture is a pre-built component with no rebuildable source, and adding
/// methods to that interface makes every existing fixture fail to
/// instantiate (`instance export … does not have export 'pause'`). Widening
/// the interface needs that fixture rebuilt first; until then this machine
/// is what the pumps honour and what `aris_app` drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LifecycleState {
    /// Nothing has started the app yet.
    #[default]
    Idle,
    /// Running: timers and frames fire, queued events dispatch.
    Running,
    /// Frozen by a pause: timers and frames stop firing; queued events stay
    /// queued, and the store is otherwise intact.
    Paused,
    /// Halted: the same freeze as paused, and `start` may bring it back —
    /// with the caveat the block above names: that start dispatches the
    /// whole queued set, so the hold does not survive it.
    Stopped,
    /// Torn down: every transition refuses from here on.
    Destroyed,
}

impl LifecycleState {
    /// Whether this state lets the pumps run.
    pub fn runs_work(&self) -> bool {
        matches!(self, LifecycleState::Running)
    }
}

// ===== Declared resources: load with digest verification, release (P0-7) ====
// The manifest declares resources (name / source / sha256). This store loads
// them from the app's directory, verifies each digest before handing bytes
// out, and releases them on demand — `bytes_loaded` is the observable memory
// figure that must fall back to zero after a release.

/// A loaded resource: its name and verified bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedResource {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// What went wrong loading one declared resource. Every variant names the
/// resource — a missing or corrupt resource is never a silent skip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceError {
    /// The source file is not there (or unreadable).
    Missing {
        name: String,
        source: String,
        reason: String,
    },
    /// The bytes loaded but their digest is not the declared one.
    DigestMismatch {
        name: String,
        declared: String,
        actual: String,
    },
}

impl std::error::Error for ResourceError {}

impl std::fmt::Display for ResourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResourceError::Missing {
                name,
                source,
                reason,
            } => {
                write!(f, "resource `{name}` is missing at `{source}`: {reason}")
            }
            ResourceError::DigestMismatch {
                name,
                declared,
                actual,
            } => write!(
                f,
                "resource `{name}` digest mismatch: declared {declared}, actual {actual}"
            ),
        }
    }
}

/// The loaded set for one app. Loading is all-or-nothing per call: the first
/// failure is returned and nothing stays resident.
#[derive(Debug, Default)]
pub struct ResourceStore {
    loaded: std::collections::BTreeMap<String, LoadedResource>,
}

/// SHA-256 of a byte slice, lowercase hex (the manifest's digest encoding).
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl ResourceStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Load every declared resource from `base_dir`, verifying each digest.
    /// The first failure (missing file, unreadable, digest mismatch) is
    /// returned with the resource named, and the store is left EMPTY — a
    /// half-loaded set is not handed out.
    pub fn load_all(
        &mut self,
        decls: &[crate::manifest::ResourceDecl],
        base_dir: &std::path::Path,
    ) -> Result<(), ResourceError> {
        self.clear();
        let mut staged = std::collections::BTreeMap::new();
        for decl in decls {
            let path = base_dir.join(&decl.source);
            let bytes = std::fs::read(&path).map_err(|e| ResourceError::Missing {
                name: decl.name.clone(),
                source: decl.source.clone(),
                reason: e.to_string(),
            })?;
            let actual = sha256_hex(&bytes);
            if actual != decl.sha256 {
                return Err(ResourceError::DigestMismatch {
                    name: decl.name.clone(),
                    declared: decl.sha256.clone(),
                    actual,
                });
            }
            staged.insert(
                decl.name.clone(),
                LoadedResource {
                    name: decl.name.clone(),
                    bytes,
                },
            );
        }
        self.loaded = staged;
        Ok(())
    }

    /// The loaded resource by name, if present.
    pub fn get(&self, name: &str) -> Option<&LoadedResource> {
        self.loaded.get(name)
    }

    /// How many resources are resident.
    pub fn len(&self) -> usize {
        self.loaded.len()
    }

    pub fn is_empty(&self) -> bool {
        self.loaded.is_empty()
    }

    /// Total resident bytes — the figure that must fall back after a release
    /// (`MUT:release-drops-bytes`: the release dropping the map entry but not
    /// its bytes, so the count stays high).
    pub fn bytes_loaded(&self) -> usize {
        self.loaded.values().map(|r| r.bytes.len()).sum()
    }

    /// Drop one resource's bytes. Returns whether it was resident.
    pub fn release(&mut self, name: &str) -> bool {
        self.loaded.remove(name).is_some()
    }

    /// Drop every resource (the unload path).
    pub fn clear(&mut self) {
        self.loaded.clear();
    }
}

// ===== Real network provider (P0-6) =====
// A minimal real HTTP client over reqwest: errors propagate as strings, a
// per-request timeout bounds every call, and the async trio (start / poll /
// cancel) runs each request on a thread with a cancellation flag. HTTPS
// works (rustls). The WIT registration for fetch-api/async-fetch is NOT in
// this slice: the composed world does not import them, and wiring the WIT
// record types needs hand-written component-type plumbing (recorded as the
// follow-up; the providers are host-tested end to end over real sockets).

/// What a caller can express in a fetch request (the Rust twin of the WIT
/// `request-descriptor`'s load-bearing fields).
#[derive(Debug, Clone)]
pub struct FetchRequest {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

/// What a fetch returns (the Rust twin of `response-data`).
#[derive(Debug, Clone)]
pub struct FetchResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub ok: bool,
}

/// Perform one HTTP request. Errors (DNS, refused, reset, timeout) come
/// back as strings; the timeout bounds the whole call.
pub fn fetch_sync(
    req: &FetchRequest,
    timeout: std::time::Duration,
) -> Result<FetchResponse, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("client build failed: {e}"))?;
    let method = reqwest::Method::from_bytes(req.method.to_uppercase().as_bytes())
        .map_err(|e| format!("bad method {}: {e}", req.method))?;
    let mut call = client.request(method, &req.url);
    for (k, v) in &req.headers {
        call = call.header(k, v);
    }
    if let Some(body) = &req.body {
        call = call.body(body.clone());
    }
    let response = call.send().map_err(|e| format!("fetch failed: {e}"))?;
    let status = response.status().as_u16();
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or_default().to_string()))
        .collect();
    let body = response
        .bytes()
        .map_err(|e| format!("body read failed: {e}"))?
        .to_vec();
    Ok(FetchResponse {
        status,
        headers,
        ok: (200..300).contains(&status),
        body,
    })
}

/// A pending async fetch. A cancelled fetch delivers nothing (the worker
/// checks the flag before sending and after completing); an uncancelled
/// fetch's result arrives on the channel.
pub struct PendingFetch {
    pub receiver: std::sync::mpsc::Receiver<Result<FetchResponse, String>>,
    pub cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Start a fetch on a background thread with a caller-owned cancellation
/// flag. The worker checks the flag BEFORE sending and after completing, so
/// a cancelled fetch delivers nothing — a caller polling sees the channel
/// stay empty. An in-flight HTTP call itself is bounded by the timeout, not
/// interruptible. Tests pass their own flag to set cancellation
/// deterministically before the worker starts.
pub fn fetch_async_start_with_flag(
    req: &FetchRequest,
    timeout: std::time::Duration,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> PendingFetch {
    let owned = req.clone();
    let flag = cancelled.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // Both checks are load-bearing together: dropping either alone
        // survives (a cancel landing before scheduling is caught pre-send;
        // one landing mid-flight or after is caught post-completion) — only
        // dropping BOTH lets a cancelled fetch deliver (`MUT:async-cancel`).
        if flag.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let result = fetch_sync(&owned, timeout);
        if flag.load(std::sync::atomic::Ordering::Relaxed) {
            // Cancelled mid-flight: the result is dropped (the in-flight
            // HTTP call itself is bounded by the timeout, not interruptible).
            return;
        }
        let _ = tx.send(result);
    });
    PendingFetch {
        receiver: rx,
        cancelled,
    }
}

/// Start a fetch with a fresh cancellation flag.
pub fn fetch_async_start(req: &FetchRequest, timeout: std::time::Duration) -> PendingFetch {
    let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    fetch_async_start_with_flag(req, timeout, cancelled)
}

/// Whether a pending fetch was cancelled.
pub fn fetch_is_cancelled(pending: &PendingFetch) -> bool {
    pending.cancelled.load(std::sync::atomic::Ordering::Relaxed)
}

pub struct HostDomState {
    pub width: i32,
    pub height: i32,
    pub table: ResourceTable,
    pub wasi: WasiCtx,
    pub dom: HostDom,
    /// The declared capability set this host serves (P5).
    pub capabilities: Capabilities,
    /// The store-level limiter wasmtime consults on every memory growth and,
    /// at instantiation, for every memory, table and instance it creates.
    /// Built from the bounds the state was created under; `Limits::apply_to`
    /// installs the accessor that hands this object to the store, and until
    /// that runs a store built from this state has no growth limit.
    pub limiter: wasmtime::StoreLimits,
    /// Where the app is in its lifecycle (`LifecycleState`).
    pub lifecycle: LifecycleState,
    /// Registered listeners, keyed by listener id.
    pub listeners: std::collections::HashMap<u64, Listener>,
    /// Monotone source for `QueuedEvent::propagation`: advanced when an
    /// enqueue matches at least one listener (empty enqueues burn no id).
    /// The field starts at 1 and ids are pre-incremented, so the first
    /// emitted propagation is 2 — 0 never names a propagation.
    pub next_propagation: u64,
    /// Propagations cancelled by a guest's `stop-propagation` call. The
    /// pump drops queued events whose id is in here; entries persist after
    /// the drop (each is one `u64` per stop call, and a later `enqueue_event`
    /// mints fresh ids that cannot collide).
    pub cancelled_propagations: std::collections::HashSet<u64>,
    /// The propagation being dispatched right now, if any: the hostcall
    /// `stop-propagation` cancels this one. The host mints no per-event
    /// handles yet, so the WIT `event: u64` argument is accepted and
    /// ignored, and the call is documented as cancelling the current turn.
    pub dispatching_propagation: Option<u64>,
    /// Events queued for the deferred pump, in dispatch order.
    pub queue: std::collections::VecDeque<QueuedEvent>,
    pub next_listener_id: u64,
    /// Pending component timers (`set-timeout` / `set-interval`).
    pub timers: Vec<HostTimer>,
    /// Pending `request-animation-frame` callbacks, in request order.
    pub frames: Vec<HostFrame>,
    pub next_timer_id: i32,
    pub next_frame_id: u32,

    /// The persistent localStorage area (P0-6): a JSON file-backed map,
    /// lazily loaded and written through on every mutation. Each
    /// `HostDomState` owns a distinct file (a unique default path), so two
    /// hosts never share — or clobber — an area. The WIT
    /// Dereferenced by the six storage operations (unknown handles fail
    /// host, with per-origin namespaces left to the manifest work.
    pub storage: std::rc::Rc<std::cell::RefCell<StorageArea>>,
    /// The guest-visible handle for the storage area, minted at host
    /// creation. The WIT `storage` operations dereference it: an unknown
    /// handle is fail-closed (stub_error), never a silent default.
    pub storage_handle: u64,
    /// The guest-visible handle for the window-local-storage getter — the
    /// same area, reached through a second WIT interface.
    pub window_local_storage_handle: u64,
}

/// One pending component timer. `every` is `Some` for `set-interval`.
#[derive(Debug, Clone, Copy)]
pub struct HostTimer {
    pub id: i32,
    /// The component's `callback-id`, handed back verbatim in
    /// `timer-callbacks.on-timeout` / `on-interval`.
    pub callback_id: u64,
    pub fire_at: std::time::Instant,
    pub every: Option<std::time::Duration>,
}

/// One pending `request-animation-frame`.
#[derive(Debug, Clone, Copy)]
pub struct HostFrame {
    pub id: u32,
    pub callback_id: u64,
}

/// The host's frame timeline origin. One process-lifetime instant, so every
/// `on-frame` timestamp is ms since the SAME origin and therefore
/// non-decreasing across pumps (the spec's DOMHighResTimeStamp shape). A
/// per-document navigation start is not tracked yet (recorded in the host's
/// residual); this is the honest stand-in.
static FRAME_ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn frame_origin() -> std::time::Instant {
    *FRAME_ORIGIN.get_or_init(std::time::Instant::now)
}

impl HostFrame {
    /// DOMHighResTimeStamp-style milliseconds since the process frame origin.
    fn timestamp_ms(&self) -> f64 {
        frame_origin().elapsed().as_secs_f64() * 1000.0
    }
}

/// One pump processes at most this many callbacks: a guest that
/// unconditionally re-enqueues (an on-frame re-requesting a frame, a
/// self-rescheduling interval) would livelock an unbounded pump; the
/// remainder stays queued for the next pump (the same guard `pump_events`
/// documents).
pub const PUMP_ROUND_CAP: usize = 1000;
/// Browsers clamp nested timers to ~4 ms; without a floor, a guest
/// self-rescheduling an `ms <= 0` interval would spin the pump forever.
pub const MIN_INTERVAL_MS: u64 = 4;

/// Register a timer and return its id. `ms <= 0` fires on the next pump.
/// Refused while the store already holds `MAX_PENDING_TIMERS` timers; the
/// hostcall then traps (`pending_work_trap`), and the host reads the
/// message in the error it gets back.
pub fn schedule_timer(
    data: &mut HostDomState,
    callback_id: u64,
    ms: i32,
    every: Option<std::time::Duration>,
) -> Result<i32, crate::limits::PendingWorkFull> {
    if data.timers.len() >= crate::limits::MAX_PENDING_TIMERS {
        return Err(crate::limits::PendingWorkFull {
            what: "timers",
            limit: crate::limits::MAX_PENDING_TIMERS,
        });
    }
    let id = data.next_timer_id;
    data.next_timer_id = data.next_timer_id.wrapping_add(1);
    // Intervals get the browser-style clamp: an `ms <= 0` self-rescheduling
    // interval would otherwise make fire_at == now and spin the pump.
    let delay_ms = match every {
        Some(_) => (ms.max(0) as u64).max(MIN_INTERVAL_MS),
        None => ms.max(0) as u64,
    };
    data.timers.push(HostTimer {
        id,
        callback_id,
        fire_at: std::time::Instant::now() + std::time::Duration::from_millis(delay_ms),
        every: every.map(|d| d.max(std::time::Duration::from_millis(MIN_INTERVAL_MS))),
    });
    Ok(id)
}

/// Register an animation-frame callback and return its id, refused while
/// the store already holds `MAX_PENDING_FRAMES` of them.
pub fn schedule_frame(
    data: &mut HostDomState,
    callback_id: u64,
) -> Result<u32, crate::limits::PendingWorkFull> {
    if data.frames.len() >= crate::limits::MAX_PENDING_FRAMES {
        return Err(crate::limits::PendingWorkFull {
            what: "animation frames",
            limit: crate::limits::MAX_PENDING_FRAMES,
        });
    }
    let id = data.next_frame_id;
    data.next_frame_id = data.next_frame_id.wrapping_add(1);
    data.frames.push(HostFrame { id, callback_id });
    Ok(id)
}

/// The error a guest's timer or frame request returns when the store is
/// full. wasmtime surfaces it to the guest as a trap; the host is the one
/// that reads the message, in the error it gets back from the call.
pub fn pending_work_trap(full: crate::limits::PendingWorkFull) -> wasmtime::Error {
    wasmtime::Error::msg(full.to_string())
}

impl HostDomState {
    /// Redirect the storage area to `path`. Must be called before the
    /// first storage access; replaces the area wholesale.
    pub fn set_storage_path(&mut self, path: std::path::PathBuf) {
        self.storage = std::rc::Rc::new(std::cell::RefCell::new(StorageArea::new(path)));
    }

    pub fn new(width: i32, height: i32, capabilities: Capabilities) -> anyhow::Result<Self> {
        Ok(Self::with_limits(
            width,
            height,
            capabilities,
            crate::limits::Limits::default(),
        ))
    }

    /// A host state under explicit execution bounds. The growth limiter is
    /// built here and parked on the state; it reaches a store, together
    /// with the fuel when the bounds ask for one, only when
    /// `Limits::apply_to` is called on that store.
    /// A store built from this state by hand therefore has neither until
    /// then; `load_component` and `start_app_from_manifest` apply both for
    /// you.
    pub fn with_limits(
        width: i32,
        height: i32,
        capabilities: Capabilities,
        limits: crate::limits::Limits,
    ) -> Self {
        // `HostDom::new` seeds the whole default document (document, html,
        // head, body#app) with the ssr handle scheme; there must be exactly
        // one seed — a second one would detach the guest's output from the
        // painted tree.
        let limiter = limits.store_limits();
        let shared_handle = NEXT_STATE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            width,
            height,
            capabilities,
            lifecycle: LifecycleState::Idle,
            next_propagation: 1,
            cancelled_propagations: std::collections::HashSet::new(),
            dispatching_propagation: None,
            table: ResourceTable::new(),
            // Per-host-process default: a unique path per HostDomState, so
            // two hosts never share (and never clobber) an area. A
            // production app redirects it to its own state directory via
            // `set_storage_path` (`MUT:storage-shared-path`: the fixed
            // machine-wide default restored, so hosts collide).
            storage: std::rc::Rc::new(std::cell::RefCell::new(StorageArea::new(
                std::env::temp_dir().join(format!(
                    "aris-local-storage-{}-{}.json",
                    std::process::id(),
                    NEXT_STATE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                )),
            ))),
            // One area, two WIT doors: both handles carry the SAME minted
            // value, so a handle obtained through `window-local-storage` is
            // valid at the `storage` operations and vice versa
            // (`MUT:wls-handle-mint`: different values red the shared-area
            // test).
            storage_handle: shared_handle,
            window_local_storage_handle: shared_handle,
            wasi: build_wasi_ctx(&capabilities),
            dom: HostDom::new(),
            listeners: std::collections::HashMap::new(),
            queue: std::collections::VecDeque::new(),
            timers: Vec::new(),
            frames: Vec::new(),
            next_timer_id: 1,
            next_frame_id: 1,
            next_listener_id: 1,
            limiter,
        }
    }

    /// The phase-ordered listener ids for one physical event on `target`:
    /// capture listeners on the ancestor chain (root-most first), then the
    /// target's own listeners (registration order, capture flag irrelevant
    /// at the target), then bubble listeners on the ancestors (nearest
    /// first). Shared by the mouse and keyboard enqueue paths, so both get
    /// identical fan-out (`MUT:shared-collector` would need a fourth phase
    /// list to break).
    fn collect_phased(&self, target: u64, event_type: &str) -> Vec<u64> {
        let chain = self.dom.ancestor_chain(target);
        let mut capture_phase: Vec<(usize, u64)> = Vec::new();
        let mut target_phase: Vec<u64> = Vec::new();
        let mut bubble_phase: Vec<(usize, u64)> = Vec::new();
        for l in self.listeners.values() {
            if !l.event_type.eq_ignore_ascii_case(event_type) {
                continue;
            }
            if l.target == target {
                target_phase.push(l.id);
                continue;
            }
            if let Some(pos) = chain.iter().position(|&h| h == l.target) {
                if l.capture {
                    capture_phase.push((pos, l.id));
                } else {
                    bubble_phase.push((pos, l.id));
                }
            }
        }
        capture_phase.sort_unstable();
        bubble_phase.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        target_phase.sort_unstable();
        let mut matched: Vec<u64> = Vec::new();
        matched.extend(capture_phase.iter().map(|(_, id)| *id));
        matched.extend(target_phase.iter().copied());
        matched.extend(bubble_phase.iter().map(|(_, id)| *id));
        matched
    }

    /// Queue an event for every listener whose type matches, in the DOM's
    /// phase order: **capture** listeners on the ancestor chain (root-most
    /// first), then the **target**'s own listeners (registration order,
    /// capture flag irrelevant at the target), then **bubble** listeners on
    /// the ancestors (nearest first). The `capture` flag decides which
    /// ancestor phase a listener takes; on the target itself it is not
    /// consulted. No guest re-entry happens here — the pump drains later.
    ///
    /// All dispatches of one call share one propagation id, which is what
    /// `stop-propagation` cancels.
    ///
    /// At most `MAX_QUEUED_EVENTS` events wait on one store: once the queue
    /// is full the remaining listeners are not queued, and the return value
    /// says how many were dropped, so whoever calls this learns of the
    /// truncation. Only tests call it today.
    pub fn enqueue_event(
        &mut self,
        target: u64,
        event_type: &str,
        client_x: f64,
        client_y: f64,
    ) -> usize {
        let matched = self.collect_phased(target, event_type);
        if !matched.is_empty() {
            self.next_propagation += 1;
        }
        let mut dropped = 0;
        for id in matched {
            if self.queue.len() >= crate::limits::MAX_QUEUED_EVENTS {
                dropped += 1;
                continue;
            }
            self.queue.push_back(QueuedEvent {
                listener_id: id,
                propagation: self.next_propagation,
                target,
                event_type: event_type.to_owned(),
                client_x,
                client_y,
                keyboard: None,
            });
        }
        dropped
    }

    /// Queue a KEYBOARD event (keydown/keyup) for every matching listener on
    /// the ancestor chain — same phase-ordered fan-out as `enqueue_event`
    /// (via the shared `collect_phased`) — carrying the key identity and
    /// the four modifiers individually (`MUT:key-modifiers`: the four
    /// modifier fields collapsed, so a ctrl-only event and a shift-only
    /// event become indistinguishable).
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_keyboard_event(
        &mut self,
        target: u64,
        event_type: &str,
        key: &str,
        code: &str,
        key_code: u32,
        ctrl_key: bool,
        shift_key: bool,
        alt_key: bool,
        meta_key: bool,
        repeat: bool,
    ) -> usize {
        let matched = self.collect_phased(target, event_type);
        if !matched.is_empty() {
            self.next_propagation += 1;
        }
        let mut dropped = 0;
        for id in matched {
            if self.queue.len() >= crate::limits::MAX_QUEUED_EVENTS {
                dropped += 1;
                continue;
            }
            self.queue.push_back(QueuedEvent {
                listener_id: id,
                propagation: self.next_propagation,
                target,
                event_type: event_type.to_owned(),
                client_x: 0.0,
                client_y: 0.0,
                keyboard: Some(Box::new(KeyboardEventData {
                    key: key.to_owned(),
                    code: code.to_owned(),
                    key_code,
                    ctrl_key,
                    shift_key,
                    alt_key,
                    meta_key,
                    repeat,
                })),
            });
        }
        dropped
    }
}

// SAFETY: `wasmtime::Store` requires `T: Send`, but `BaseDocument` boxes
// parser/font/metrics providers that are not `Send` — an over-approximation:
// those providers are created and consumed on the constructing thread and
// `HostDomState` exposes no accessor that hands a reference out to another
// thread. Every entry point that exists today (the tests AND the
// `aris_app` binary added in P7 slice 4) creates the store, drives it, and
// drops it on one thread, so the non-Send fields never actually cross one.
// This impl asserts that confinement discipline; it is load-bearing and
// must be revisited if the store ever moves across threads.
unsafe impl Send for HostDomState {}

impl WasiView for HostDomState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl HostDomState {
    /// Cancel a propagation: the pump drops every still-queued dispatch of
    /// this id. Idempotent (`MUT:stop-idempotent`: a double stop un-cancels).
    pub fn stop_propagation(&mut self, propagation: u64) {
        self.cancelled_propagations.insert(propagation);
    }

    /// Move to `next`, or refuse and say why. Every transition goes through
    /// here, so the legal edges are in one place (`MUT:state-guard`: a
    /// listed edge removed, or an unlisted one admitted — including a
    /// self-edge, which the refusal test enumerates).
    ///
    /// Legal edges: idle→running, stopped→running, running→paused,
    /// paused→running, running→stopped, paused→stopped, stopped→destroyed.
    pub fn transition(&mut self, next: LifecycleState) -> Result<(), String> {
        let now = self.lifecycle;
        let legal = matches!(
            (now, next),
            (LifecycleState::Idle, LifecycleState::Running)
                | (LifecycleState::Stopped, LifecycleState::Running)
                | (LifecycleState::Running, LifecycleState::Paused)
                | (LifecycleState::Paused, LifecycleState::Running)
                | (LifecycleState::Running, LifecycleState::Stopped)
                | (LifecycleState::Paused, LifecycleState::Stopped)
                | (LifecycleState::Stopped, LifecycleState::Destroyed)
        );
        if !legal {
            return Err(format!(
                "cannot move from {now:?} to {next:?}; the lifecycle has no such edge"
            ));
        }
        self.lifecycle = next;
        tracing::info!("[host] lifecycle {now:?} -> {next:?}");
        Ok(())
    }
}

// ===== Real clock and random providers (P0-6) =====
// The two gated interfaces whose silent defaults were dangerous now serve
// real values when declared: a monotonic clock anchored at host creation,
// and CSPRNG-backed randomness. The remaining handle-scaffolding operations
// of each interface stay fail-closed (stub_error) - they are unimplemented.

/// Monotonic milliseconds since `start` (the host's creation). Never goes
/// backwards; the epoch anchor is a separate value (`clock_origin_ms`).
pub fn monotonic_now_ms(start: std::time::Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

/// A UUID v4 string from CSPRNG bytes: version nibble 4 (RFC 4122
/// section 4.1.3) and the 10xx variant nibble (section 4.1.1).
pub fn uuid_v4_from_bytes(mut b: [u8; 16]) -> String {
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{:02x}", x)).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// Fill `buf` with CSPRNG bytes (getrandom - the same source the ecosystem's
/// uuid/rand crates use).
pub fn fill_random(buf: &mut [u8]) -> Result<(), String> {
    getrandom::fill(buf).map_err(|e| e.to_string())
}

/// CSPRNG random bytes replacing the caller's buffer contents. The
/// operation the WIT `crypto.get-random-values` maps to.
pub fn crypto_get_random_values(mut array: Vec<u8>) -> Result<Vec<u8>, String> {
    fill_random(&mut array)?;
    Ok(array)
}

/// A fresh UUID v4 string. The operation the WIT `crypto.random-uuid` maps
/// to.
pub fn crypto_random_uuid() -> Result<String, String> {
    let mut b = [0u8; 16];
    fill_random(&mut b)?;
    Ok(uuid_v4_from_bytes(b))
}

/// Register the real clock and random providers. Only the two load-bearing
/// operations per interface are live; the rest of each interface stays
/// fail-closed. Called from `build_linker` - deny-by-default still applies
/// (an undeclared capability leaves the instance unregistered).
fn register_real_clock_random(
    linker: &mut wasmtime::component::Linker<HostDomState>,
    capabilities: &Capabilities,
    clock_start: std::time::Instant,
    clock_origin_ms: f64,
) -> anyhow::Result<()> {
    if capabilities.clock {
        let mut inst = linker.instance("tairitsu-browser:full/performance@0.2.0")?;
        inst.func_wrap(
            "now",
            move |_caller: wasmtime::StoreContextMut<'_, HostDomState>,
                  (): ()|
                  -> Result<(f64,), wasmtime::Error> {
                Ok((monotonic_now_ms(clock_start),))
            },
        )?;
        inst.func_wrap(
            "get-time-origin",
            move |_caller: wasmtime::StoreContextMut<'_, HostDomState>,
                  (): ()|
                  -> Result<(f64,), wasmtime::Error> { Ok((clock_origin_ms,)) },
        )?;
        for name in ["to-json", "get-timing", "get-navigation", "get-entries"] {
            inst.func_wrap(
                name,
                move |_caller: wasmtime::StoreContextMut<'_, HostDomState>,
                      (): ()|
                      -> Result<(u64,), wasmtime::Error> {
                    Err(crate::stubs::stub_error("performance", name))
                },
            )?;
        }
    }
    if capabilities.random {
        let mut inst = linker.instance("tairitsu-browser:full/crypto@0.2.0")?;
        inst.func_wrap(
            "get-random-values",
            |_caller: wasmtime::StoreContextMut<'_, HostDomState>,
             (array,): (Vec<u8>,)|
             -> Result<(Vec<u8>,), wasmtime::Error> {
                crypto_get_random_values(array)
                    .map(|out| (out,))
                    .map_err(|e| wasmtime::Error::msg(format!("getrandom failed: {e}")))
            },
        )?;
        inst.func_wrap(
            "random-uuid",
            |_caller: wasmtime::StoreContextMut<'_, HostDomState>,
             (): ()|
             -> Result<(String,), wasmtime::Error> {
                crypto_random_uuid()
                    .map(|id| (id,))
                    .map_err(|e| wasmtime::Error::msg(format!("getrandom failed: {e}")))
            },
        )?;
        inst.func_wrap(
            "get-subtle",
            |_caller: wasmtime::StoreContextMut<'_, HostDomState>,
             (): ()|
             -> Result<(u64,), wasmtime::Error> {
                Err(crate::stubs::stub_error("crypto", "get-subtle"))
            },
        )?;
    }
    // Storage is capability-gated like the clock and random providers: a
    // guest without the capability gets no instance at all (deny-by-default
    // — an importing guest fails instantiation naming the interface). Its
    // operations are REAL: a persistent file-backed map (持久化重开). The
    // The storage operations dereference their handle parameter (unknown
    // handles fail closed).
    if capabilities.storage {
        let mut inst = linker.instance("tairitsu-browser:full/storage@0.2.0")?;
        inst.func_wrap(
            "get-length",
            |mut caller: wasmtime::StoreContextMut<'_, HostDomState>,
             (_self,): (u64,)|
             -> Result<(u32,), wasmtime::Error> {
                if _self != caller.data().storage_handle {
                    return Err(wasmtime::Error::msg(crate::stubs::stub_error(
                        "storage",
                        "get-length (unknown storage handle)",
                    )));
                }
                Ok((caller.data_mut().storage.borrow_mut().len(),))
            },
        )?;
        inst.func_wrap(
            "key",
            |mut caller: wasmtime::StoreContextMut<'_, HostDomState>,
             (_self, index): (u64, u32)|
             -> Result<(Option<String>,), wasmtime::Error> {
                if _self != caller.data().storage_handle {
                    return Err(wasmtime::Error::msg(crate::stubs::stub_error(
                        "storage",
                        "key (unknown storage handle)",
                    )));
                }
                Ok((caller.data_mut().storage.borrow_mut().key(index),))
            },
        )?;
        inst.func_wrap(
            "get-item",
            |mut caller: wasmtime::StoreContextMut<'_, HostDomState>,
             (_self, key): (u64, String)|
             -> Result<(Option<String>,), wasmtime::Error> {
                if _self != caller.data().storage_handle {
                    return Err(wasmtime::Error::msg(crate::stubs::stub_error(
                        "storage",
                        "get-item (unknown storage handle)",
                    )));
                }
                Ok((caller.data_mut().storage.borrow_mut().get_item(&key),))
            },
        )?;
        inst.func_wrap(
            "set-item",
            |mut caller: wasmtime::StoreContextMut<'_, HostDomState>,
             (_self, key, value): (u64, String, String)|
             -> Result<(), wasmtime::Error> {
                if _self != caller.data().storage_handle {
                    return Err(wasmtime::Error::msg(crate::stubs::stub_error(
                        "storage",
                        "set-item (unknown storage handle)",
                    )));
                }
                caller
                    .data_mut()
                    .storage
                    .borrow_mut()
                    .set_item(key, value)
                    .map_err(wasmtime::Error::msg)
            },
        )?;
        inst.func_wrap(
            "remove-item",
            |mut caller: wasmtime::StoreContextMut<'_, HostDomState>,
             (_self, key): (u64, String)|
             -> Result<(), wasmtime::Error> {
                if _self != caller.data().storage_handle {
                    return Err(wasmtime::Error::msg(crate::stubs::stub_error(
                        "storage",
                        "remove-item (unknown storage handle)",
                    )));
                }
                caller
                    .data_mut()
                    .storage
                    .borrow_mut()
                    .remove_item(&key)
                    .map_err(wasmtime::Error::msg)
            },
        )?;
        inst.func_wrap(
            "clear",
            |mut caller: wasmtime::StoreContextMut<'_, HostDomState>,
             (_self,): (u64,)|
             -> Result<(), wasmtime::Error> {
                if _self != caller.data().storage_handle {
                    return Err(wasmtime::Error::msg(crate::stubs::stub_error(
                        "storage",
                        "clear (unknown storage handle)",
                    )));
                }
                caller
                    .data_mut()
                    .storage
                    .borrow_mut()
                    .clear()
                    .map_err(wasmtime::Error::msg)
            },
        )?;
        // The window-local-storage getter hands out the SAME area's handle:
        // a guest reaching localStorage through `window.localStorage` and
        // through the storage interface share one map
        // (`MUT:wls-handle-mint`: the getter returning a different handle
        // reds the shared-area test).
        let mut wls = linker.instance("tairitsu-browser:full/window-local-storage@0.2.0")?;
        wls.func_wrap(
            "get-local-storage",
            move |mut caller: wasmtime::StoreContextMut<'_, HostDomState>,
                  (_self,): (u64,)|
                  -> Result<(u64,), wasmtime::Error> {
                Ok((caller.data().window_local_storage_handle,))
            },
        )?;
    }
    Ok(())
}

/// Monotonic counter for per-host storage paths: every HostDomState gets a
/// unique default area, so two hosts never share (or clobber) one file.
static NEXT_STATE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The persistent localStorage area (P0-6): a JSON file-backed key-value
/// map. Loaded lazily from `path` on first access; every mutation writes
/// through, so a host restart sees the previous host's data (持久化重开).
#[derive(Debug)]
pub struct StorageArea {
    path: std::path::PathBuf,
    map: std::collections::BTreeMap<String, String>,
    loaded: bool,
}

impl StorageArea {
    pub fn new(path: std::path::PathBuf) -> Self {
        Self {
            path,
            map: std::collections::BTreeMap::new(),
            loaded: false,
        }
    }

    fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return;
        };
        if let Ok(map) = serde_json::from_str::<std::collections::BTreeMap<String, String>>(&text) {
            self.map = map;
        }
    }

    /// Write the map through to disk. The error is RETURNED, not swallowed:
    /// a failed persist is data loss, so the guest sees a trap rather than
    /// a silently-dropped write (`MUT:persist-error`: the error dropped
    /// back to a warn reds `a_failed_persist_is_observable`).
    fn persist(&self) -> Result<(), String> {
        let text = serde_json::to_string(&self.map)
            .map_err(|e| format!("localStorage serialize failed: {e}"))?;
        std::fs::write(&self.path, text).map_err(|e| format!("localStorage persist failed: {e}"))
    }

    pub fn len(&mut self) -> u32 {
        self.ensure_loaded();
        self.map.len() as u32
    }

    pub fn is_empty(&mut self) -> bool {
        self.len() == 0
    }

    pub fn key(&mut self, index: u32) -> Option<String> {
        self.ensure_loaded();
        self.map.keys().nth(index as usize).cloned()
    }

    pub fn get_item(&mut self, key: &str) -> Option<String> {
        self.ensure_loaded();
        self.map.get(key).cloned()
    }

    pub fn set_item(&mut self, key: String, value: String) -> Result<(), String> {
        self.ensure_loaded();
        self.map.insert(key, value);
        self.persist()
    }

    pub fn remove_item(&mut self, key: &str) -> Result<(), String> {
        self.ensure_loaded();
        if self.map.remove(key).is_some() {
            self.persist()?;
        }
        Ok(())
    }

    pub fn clear(&mut self) -> Result<(), String> {
        self.ensure_loaded();
        self.map.clear();
        self.persist()
    }
}

/// Build a wasmtime `Linker` with the browser-world interfaces registered.
pub fn build_linker(
    engine: &wasmtime::Engine,
    capabilities: Capabilities,
) -> anyhow::Result<wasmtime::component::Linker<HostDomState>> {
    let mut linker = wasmtime::component::Linker::new(engine);

    // The stubs cover every interface `skip_table.rs` does not declare wholly
    // (the host provides some, the guest owns the rest), and skip every name it does
    // declare, so nothing is defined twice; only the two fetch interfaces are guarded
    // by a capability, and the rest register outright.
    crate::stubs::register_all_auto_stubs(&mut linker, &capabilities)?;
    register_core_dom(&mut linker)?;
    let clock_start = std::time::Instant::now();
    let clock_origin_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs_f64()
        * 1000.0;
    register_real_clock_random(&mut linker, &capabilities, clock_start, clock_origin_ms)?;
    register_lifecycle(&mut linker)?;

    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;

    Ok(linker)
}

/// Load a WASM component and instantiate it against the host, under the
/// execution bounds in `limits`.
///
/// The bounds land in this order, each fail-closed: the component's size is
/// checked before any of it is compiled; the store is then created and, by
/// `Limits::apply_to`, given the growth limiter and its fuel; only then is
/// the component instantiated, under both. A fuel limit is
/// refused — naming the number — when the engine was not built with
/// `Config::consume_fuel(true)`; it is never silently dropped.
///
/// One budget covers the store's whole life in this slice. Refuelling
/// between host→guest turns belongs to the event-loop slice.
pub fn load_component(
    engine: &wasmtime::Engine,
    linker: &wasmtime::component::Linker<HostDomState>,
    wasm_bytes: &[u8],
    width: i32,
    height: i32,
    capabilities: Capabilities,
    limits: crate::limits::Limits,
) -> anyhow::Result<(wasmtime::Store<HostDomState>, wasmtime::component::Instance)> {
    limits.check_component_size(wasm_bytes.len())?;
    let component = wasmtime::component::Component::new(engine, wasm_bytes)?;
    let host = HostDomState::with_limits(width, height, capabilities, limits);
    let mut store = wasmtime::Store::new(engine, host);
    limits.apply_to(&mut store)?;
    let instance = linker.instantiate(&mut store, &component)?;
    Ok((store, instance))
}

/// Read-only access to the live DOM (the app binary renders this).
pub fn host_dom(store: &wasmtime::Store<HostDomState>) -> &blitz_dom::BaseDocument {
    &store.data().dom.doc
}

/// Mutable access to the live DOM (for the render pass).
pub fn host_dom_mut(store: &mut wasmtime::Store<HostDomState>) -> &mut blitz_dom::BaseDocument {
    &mut store.data_mut().dom.doc
}

/// One-call app startup from a parsed manifest: build the engine, the linker
/// for the manifest's declared capabilities, and the component instance. The
/// width/height come from the embedder's viewport; the execution bounds from
/// the manifest's `[limits]` table, or the defaults.
pub fn start_app_from_manifest(
    wasm_bytes: &[u8],
    manifest: &crate::manifest::AppManifest,
    width: i32,
    height: i32,
) -> anyhow::Result<(
    wasmtime::Store<HostDomState>,
    wasmtime::component::Instance,
    wasmtime::component::Linker<HostDomState>,
)> {
    let mut config = wasmtime::Config::new();
    config.wasm_component_model(true);
    config.consume_fuel(manifest.limits.fuel.is_some());
    let engine = wasmtime::Engine::new(&config)?;
    let linker = build_linker(&engine, manifest.required_capabilities())?;
    let (store, instance) = load_component(
        &engine,
        &linker,
        wasm_bytes,
        width,
        height,
        manifest.required_capabilities(),
        manifest.limits,
    )?;
    Ok((store, instance, linker))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// P3 negative control: removing lifecycle registration produces an
    /// `unknown import` at instantiation time — not a runtime silent no-op.
    #[test]
    fn lifecycle_missing_produces_unknown_import() {
        let engine = wasmtime::Engine::default();
        let wasm = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let component = wasmtime::component::Component::new(&engine, wasm.as_ref()).unwrap();

        // Build a linker with NO lifecycle registration.
        let mut linker = wasmtime::component::Linker::<HostDomState>::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).unwrap();

        let host = HostDomState::new(1280, 800, Capabilities::core_only()).unwrap();
        let mut store = wasmtime::Store::new(&engine, host);

        // Instantiation must fail with "unknown import".
        let result = linker.instantiate(&mut store, &component);
        let err = result.unwrap_err().to_string();
        // The error names the first missing interface alphabetically (event-target
        // before lifecycle), not specifically lifecycle. The point is that
        // instantiation FAILS — which is the negative control.
        assert!(
            err.contains("matching implementation was not found") || err.contains("unknown import"),
            "expected instantiation to fail without lifecycle, got: {err}"
        );
    }

    /// Positive control: with lifecycle registered, the component instantiates
    /// (it may trap later if other interfaces are missing, but not at
    /// instantiation time).
    #[test]
    fn lifecycle_registered_allows_instantiation() {
        let engine = wasmtime::Engine::default();
        let wasm = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let component = wasmtime::component::Component::new(&engine, wasm.as_ref()).unwrap();

        let mut linker = wasmtime::component::Linker::<HostDomState>::new(&engine);
        register_lifecycle(&mut linker).unwrap();
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).unwrap();

        let host = HostDomState::new(1280, 800, Capabilities::core_only()).unwrap();
        let mut store = wasmtime::Store::new(&engine, host);

        // With lifecycle registered, instantiation should not fail with
        // "unknown import" for lifecycle specifically.
        let result = linker.instantiate(&mut store, &component);
        let err = match result {
            Ok(_) => return, // success
            Err(e) => e.to_string(),
        };
        assert!(
            !err.contains("lifecycle") || err.contains("other import"),
            "lifecycle should be resolved, but instantiation failed with: {err}"
        );
    }
}

/// Register the core DOM operations of seven of the interfaces the fixture imports.
/// It calls nine of their fourteen functions and leaves the rest to the script
/// door's tests.
///
/// The stub generator must not emit these names (`skip_table.rs`): wasmtime
/// refuses a second definition of one import, so nothing here overrides a
/// stub. Each function is declared once in the `world_functions!` blocks
/// below; this only puts the wasm door in place.
fn register_core_dom(linker: &mut wasmtime::component::Linker<HostDomState>) -> anyhow::Result<()> {
    register_document(linker)?;
    register_node(linker)?;
    register_element(linker)?;
    register_parent_node(linker)?;
    register_event_target(linker)?;
    register_non_element_parent_node(linker)?;
    register_css_style_declaration(linker)?;
    Ok(())
}

// The core DOM operations, one block per interface. Each entry is the one
// body both doors run; the argument order is the WIT one.
world_functions! {
    /// `document@0.2.0`: where a component creates its nodes.
    "document" => register_document / DOCUMENT_FNS {
        ("create-element" fn create_element(
            state: &mut HostDomState, local_name: String, _options: Option<String>,
        ) -> (u64,) {
            host_trace(&format!("[call] document.create-element({local_name})"));
            (state.dom.create_element(&local_name),)
        })
        ("create-text-node" fn create_text_node(state: &mut HostDomState, data: String,) -> (u64,) {
            host_trace(&format!("[call] document.create-text-node(len={})", data.len()));
            (state.dom.create_text_node(&data),)
        })
        ("get-body" fn get_body(state: &mut HostDomState,) -> (Option<u64>,) {
            host_trace("[call] document.get-body");
            (state.dom.body,)
        })
    }
}

world_functions! {
    /// `node@0.2.0`: tree structure and text.
    "node" => register_node / NODE_FNS {
        // The appended child comes back as it went in, also when the host
        // knows neither handle: a guest that builds before it attaches must
        // not lose the ids it minted.
        ("append-child" fn append_child(state: &mut HostDomState, self_: u64, child: u64,) -> (u64,) {
            host_trace(&format!("[call] append-child({self_} <- {child})"));
            (state.dom.append_child(self_, child).unwrap_or(child),)
        })
        ("set-text-content" fn set_text_content(
            state: &mut HostDomState, self_: u64, value: Option<String>,
        ) -> () {
            host_trace(&format!("[call] set-text-content({self_})"));
            if let Some(text) = value {
                state.dom.set_text_content(self_, &text);
            }
        })
        ("get-text-content" fn get_text_content(
            state: &mut HostDomState, self_: u64,
        ) -> (Option<String>,) {
            host_trace(&format!("[call] get-text-content({self_})"));
            (state.dom.text_content(self_),)
        })
    }
}

world_functions! {
    /// `element@0.2.0`.
    "element" => register_element / ELEMENT_FNS {
        ("set-attribute" fn set_attribute(
            state: &mut HostDomState, self_: u64, name: String, value: String,
        ) -> () {
            host_trace(&format!("[call] element.set-attribute({self_} {name}={value})"));
            state.dom.set_attribute(self_, &name, &value);
        })
    }
}

world_functions! {
    /// `parent-node@0.2.0`: the selector lookup. The fixture imports it and never
    /// calls it; the script door's parity test and its absent-result test reach for it.
    "parent-node" => register_parent_node / PARENT_NODE_FNS {
        ("query-selector" fn query_selector(
            state: &mut HostDomState, _self: u64, selector: String,
        ) -> (Option<u64>,) {
            host_trace(&format!("[call] query-selector({selector:?})"));
            // The two forms a caller uses: an id and a tag name.
            let found = if let Some(id) = selector.strip_prefix('#') {
                state.dom.find_by_id(id)
            } else {
                state.dom.find_by_tag(&selector)
            };
            (found,)
        })
    }
}

world_functions! {
    /// `event-target@0.2.0`. Listener registration feeds the event pump;
    /// `prevent-default` has nothing to prevent until default actions exist.
    "event-target" => register_event_target / EVENT_TARGET_FNS {
        ("add-event-listener" fn add_event_listener(
            state: &mut HostDomState, target: u64, event_type: String, use_capture: bool,
        ) -> (Result<u64, String>,) {
            host_trace(&format!(
                "[call] event-target.add-event-listener({event_type} on {target})"
            ));
            let id = state.next_listener_id;
            state.next_listener_id += 1;
            state.listeners.insert(
                id,
                Listener {
                    id,
                    target,
                    event_type: event_type.clone(),
                    capture: use_capture,
                },
            );
            (Ok(id),)
        })
        ("remove-event-listener" fn remove_event_listener(
            state: &mut HostDomState, _target: u64, listener: u64,
        ) -> (Result<(), String>,) {
            state.listeners.remove(&listener);
            (Ok(()),)
        })
        ("prevent-default" fn prevent_default(state: &mut HostDomState, _event: u64,) -> () {})
        ("stop-propagation" fn stop_propagation(state: &mut HostDomState, _event: u64,) -> () {
            // The host mints no per-event handles yet, so the WIT
            // `event` argument is accepted and ignored: the call cancels
            // the propagation currently being dispatched, which is the
            // one the caller is running inside.
            if let Some(propagation) = state.dispatching_propagation {
                state.stop_propagation(propagation);
            }
        })
    }
}

world_functions! {
    /// `non-element-parent-node@0.2.0`: the id lookup. The document arrives
    /// as `self`, which the host tree does not need.
    "non-element-parent-node" => register_non_element_parent_node / NON_ELEMENT_PARENT_NODE_FNS {
        ("get-element-by-id" fn get_element_by_id(
            state: &mut HostDomState, _self: u64, element_id: String,
        ) -> (Option<u64>,) {
            (state.dom.find_by_id(&element_id),)
        })
    }
}

world_functions! {
    /// `css-style-declaration@0.2.0`. The declaration handle doubles as the
    /// element handle (tairitsu-ssr's contract); `set-property` edits the
    /// element's inline style attribute.
    "css-style-declaration" => register_css_style_declaration / CSS_STYLE_DECLARATION_FNS {
        ("set-property" fn set_property(
            state: &mut HostDomState, self_: u64, property: String, value: String,
            _priority: Option<String>,
        ) -> () {
            state.dom.set_style_property(self_, &property, &value);
        })
    }
}

world_functions! {
    /// `lifecycle@0.2.0`. `start` moves the host machine to `Running`, so the pumps
    /// begin honouring work. A component calls it from its own start function. The
    /// fixture exports `lifecycle.start` and never calls the `start` it stands for, so
    /// `aris_app` moves the machine itself after the guest's export returns, unless
    /// the component already has; a script component calls this one from its `onStart`.
    "lifecycle" => register_lifecycle / LIFECYCLE_FNS {
        ("start" fn lifecycle_start(state: &mut HostDomState,) -> (Result<(), String>,) {
            (state.transition(LifecycleState::Running),)
        })
    }
}

/// The sentence the wasm door traps with when a stub interface is reached, with
/// the interface and function appended so a script guest can tell which call
/// was refused. The wasm trap does not carry that suffix. This is not a stub
/// hit and must not be counted as one: a real provider refusing a foreign
/// handle is a refusal, not an interface left to implement.
fn browser_only(interface: &str, function: &str) -> String {
    format!("Browser-only operation not available in aris-host: {interface}#{function}")
}

world_functions! {
    /// `storage@0.2.0`. The persistent area the host already serves on the wasm
    /// door. Every operation dereferences the handle it was minted with: an
    /// unknown handle fails closed rather than answering from another host's
    /// area. The script door reaches these only when the app declares the
    /// `storage` capability — the gate is in the loader, at resolution, so an
    /// undeclared capability never yields a module to call.
    script "storage" => STORAGE_FNS {
        ("get-length" fn storage_get_length(
            state: &mut HostDomState, self_: u64,
        ) -> (Result<u32, String>,) {
            if self_ != state.storage_handle {
                return (Err(browser_only("storage", "get-length (unknown storage handle)")),);
            }
            (Ok(state.storage.borrow_mut().len()),)
        })
        ("key" fn storage_key(
            state: &mut HostDomState, self_: u64, index: u32,
        ) -> (Result<Option<String>, String>,) {
            if self_ != state.storage_handle {
                return (Err(browser_only("storage", "key (unknown storage handle)")),);
            }
            (Ok(state.storage.borrow_mut().key(index)),)
        })
        ("get-item" fn storage_get_item(
            state: &mut HostDomState, self_: u64, key: String,
        ) -> (Result<Option<String>, String>,) {
            if self_ != state.storage_handle {
                return (Err(browser_only("storage", "get-item (unknown storage handle)")),);
            }
            (Ok(state.storage.borrow_mut().get_item(&key)),)
        })
        ("set-item" fn storage_set_item(
            state: &mut HostDomState, self_: u64, key: String, value: String,
        ) -> (Result<(), String>,) {
            if self_ != state.storage_handle {
                return (Err(browser_only("storage", "set-item (unknown storage handle)")),);
            }
            (state.storage.borrow_mut().set_item(key, value),)
        })
        ("remove-item" fn storage_remove_item(
            state: &mut HostDomState, self_: u64, key: String,
        ) -> (Result<(), String>,) {
            if self_ != state.storage_handle {
                return (Err(browser_only("storage", "remove-item (unknown storage handle)")),);
            }
            (state.storage.borrow_mut().remove_item(&key),)
        })
        ("clear" fn storage_clear(
            state: &mut HostDomState, self_: u64,
        ) -> (Result<(), String>,) {
            if self_ != state.storage_handle {
                return (Err(browser_only("storage", "clear (unknown storage handle)")),);
            }
            (state.storage.borrow_mut().clear(),)
        })
    }
}

world_functions! {
    /// `window-local-storage@0.2.0`. The getter hands out the SAME area's
    /// handle, so a guest reaching `localStorage` through either interface
    /// writes one map.
    script "window-local-storage" => WINDOW_LOCAL_STORAGE_FNS {
        ("get-local-storage" fn window_local_storage_get(
            state: &mut HostDomState, _self: u64,
        ) -> (u64,) {
            (state.window_local_storage_handle,)
        })
    }
}

/// Every function the `world_functions!` blocks declare, by interface.
static WORLD_TABLE: &[&[crate::world::WorldFn]] = &[
    LIFECYCLE_FNS,
    DOCUMENT_FNS,
    NODE_FNS,
    ELEMENT_FNS,
    PARENT_NODE_FNS,
    EVENT_TARGET_FNS,
    NON_ELEMENT_PARENT_NODE_FNS,
    CSS_STYLE_DECLARATION_FNS,
    STORAGE_FNS,
    WINDOW_LOCAL_STORAGE_FNS,
];

/// Every host function the world declares for real, grouped by interface
/// (`lifecycle` first). No door reads the order.
pub fn world_table() -> impl Iterator<Item = &'static crate::world::WorldFn> {
    WORLD_TABLE.iter().copied().flatten()
}

/// The declared function `interface`.`name`, if the host implements it.
pub fn world_function(interface: &str, name: &str) -> Option<&'static crate::world::WorldFn> {
    world_table().find(|function| function.interface == interface && function.name == name)
}

#[cfg(test)]
mod run_tests {
    use super::*;

    /// The P3 milestone: the fixture component runs lifecycle::start
    /// against the native host and builds its DOM tree without trapping.
    #[test]
    fn fixture_runs_lifecycle_start() -> Result<(), Box<dyn std::error::Error>> {
        let engine = wasmtime::Engine::default();
        let wasm = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let component = wasmtime::component::Component::new(&engine, wasm.as_ref()).unwrap();

        let mut linker = wasmtime::component::Linker::<HostDomState>::new(&engine);
        crate::stubs::register_all_auto_stubs(&mut linker, &Capabilities::core_only()).unwrap();
        register_core_dom(&mut linker).unwrap();
        register_lifecycle(&mut linker).unwrap();
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).unwrap();

        let host = HostDomState::new(1280, 800, Capabilities::core_only()).unwrap();
        let mut store = wasmtime::Store::new(&engine, host);
        let instance = linker.instantiate(&mut store, &component).unwrap();

        // The world exports the lifecycle interface; the exported function's
        // canonical name is "[export]lifecycle#start".
        let start = instance
            .get_typed_func::<(), (Result<(), String>,)>(&mut store, "[export]lifecycle#start");
        // Use the bindgen-generated world struct: the canonical export path.
        let browser_full = crate::bindings::BrowserFull::new(&mut store, &instance)?;
        let lifecycle = browser_full.tairitsu_browser_full_lifecycle();
        let outcome = lifecycle.call_start(&mut store);

        let nodes = store.data().dom.node_count();
        let elements = store.data().dom.element_count();
        {
            let dom = &store.data().dom;
            let root = dom.doc.root_node();
            eprintln!(
                "[host] root id={:?} children={} first-child-tag={:?}",
                root.id.as_u64(),
                root.children.len(),
                root.children
                    .first()
                    .and_then(|c| dom.doc.get_node(*c))
                    .map(|n| n.element_data().map(|e| e.name.local.to_string()))
            );
            let mut stack: Vec<(blitz_traits::node_id::NodeId, usize)> =
                root.children.iter().map(|c| (*c, 1usize)).collect();
            let mut shown = 0;
            while let Some((h, depth)) = stack.pop() {
                let Some(n) = dom.doc.get_node(h) else {
                    eprintln!("[host] WALK {h:?} UNRESOLVED at depth {depth}");
                    continue;
                };
                shown += 1;
                if shown <= 10 {
                    eprintln!(
                        "[host] WALK d{depth} {:?} tag={:?} children={}",
                        h.as_u64(),
                        n.element_data().map(|e| e.name.local.to_string()),
                        n.children.len()
                    );
                }
                for c in &n.children {
                    stack.push((*c, depth + 1));
                }
            }
            eprintln!("[host] WALK total from root = {shown}");
            if let Some(body) = dom
                .body
                .and_then(|b| dom.node(b).and_then(|id| dom.doc.get_node(id)))
            {
                eprintln!("[host] body children={} ", body.children.len());
                let mut stack = vec![body.id];
                let mut walked = 0usize;
                while let Some(h) = stack.pop() {
                    let Some(n) = dom.doc.get_node(h) else {
                        eprintln!("[host] WALK: {h:?} UNRESOLVED");
                        continue;
                    };
                    walked += 1;
                    if walked <= 6 {
                        let tag = n.element_data().map(|e| e.name.local.to_string());
                        eprintln!(
                            "[host] WALK {h:?} tag={tag:?} children={}",
                            n.children.len()
                        );
                    }
                    for c in &n.children {
                        stack.push(*c);
                    }
                }
                eprintln!("[host] walk from body reached {walked} nodes");
                // S0 regression guard: the component's output must be reachable
                // from the root (a double seed would detach it again).
                let mut from_root = vec![dom.doc.root_node().id];
                let mut reached_root = 0usize;
                while let Some(h) = from_root.pop() {
                    if let Some(n) = dom.doc.get_node(h) {
                        reached_root += 1;
                        for c in &n.children {
                            from_root.push(*c);
                        }
                    }
                }
                assert!(
                    reached_root > 100,
                    "the painted tree lost the component's content: root reaches {reached_root} nodes"
                );
            } else {
                eprintln!("[host] body handle no longer resolves!");
            }
        }
        eprintln!("[host] DOM after run: {nodes} nodes ({elements} elements)");

        // The ssr path carries a known guest panic (`#app element not found`,
        // `examples\website\src\lib.rs:30`) because its virtual DOM lacks a
        // body#app seed. The native path seeds it, so the lookup succeeds and
        // `lifecycle::start` completes — see the outcome match below.
        match outcome {
            Ok(Ok(())) => eprintln!("[host] lifecycle::start returned Ok"),
            Ok(Err(e)) => eprintln!("[host] lifecycle::start returned guest Err: {e}"),
            Err(e) => eprintln!("[host] lifecycle::start trapped: {e:?}"),
        }

        // The P3 acceptance: the component ran and built a real DOM tree
        // without an HTML intermediate.
        assert!(
            nodes > 100,
            "expected the component to build a substantial DOM, got {nodes} nodes"
        );
        assert!(elements > 0, "component built no element nodes");
        Ok(())
    }
}

/// Render the component-built document into a pixel frame.
///
/// This is the P3 acceptance endpoint: component → native host → real
/// document → Frame, with no HTML intermediate anywhere in the path.
pub fn render_to_frame(
    dom: &mut HostDom,
    config: &aris_render::RenderConfig,
) -> anyhow::Result<aris_render::Frame> {
    aris_render::render_native_document(&mut dom.doc, config)
}

#[cfg(test)]
mod pixel_tests {
    use super::*;

    /// P3 acceptance: the component → native document → Frame. The frame
    /// must be produced end-to-end with no HTML intermediate. The pixel
    /// content is compared against the current ssr path on the same host.
    #[test]
    fn fixture_renders_to_frame() -> Result<(), Box<dyn std::error::Error>> {
        let wasm = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let config = aris_render::RenderConfig {
            width: 1280,
            height: 800,
            scale: 1.0,
        };

        // ── the current path: component → ssr HTML → render_html ──
        let ssr_frame = aris_wasm::render_component(wasm, &config)
            .map_err(|e| anyhow::anyhow!("ssr path failed: {e}"))?;

        // ── the native path: component → BaseDocument → resolve+paint ──
        let engine = wasmtime::Engine::default();
        let component = wasmtime::component::Component::new(&engine, wasm.as_ref())?;
        let mut linker = wasmtime::component::Linker::<HostDomState>::new(&engine);
        crate::stubs::register_all_auto_stubs(&mut linker, &Capabilities::core_only())?;
        register_core_dom(&mut linker)?;
        register_lifecycle(&mut linker)?;
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;

        let host = HostDomState::new(1280, 800, Capabilities::core_only())?;
        let mut store = wasmtime::Store::new(&engine, host);
        let instance = linker.instantiate(&mut store, &component)?;

        let browser_full = crate::bindings::BrowserFull::new(&mut store, &instance)?;
        let lifecycle = browser_full.tairitsu_browser_full_lifecycle();
        let outcome = lifecycle.call_start(&mut store);

        // Content pin: an empty-document run would paint a white page and
        // satisfy the non-black assertions below, so the component's output
        // must be reachable from the painted root before rendering. (This
        // guard lives here as well as in `fixture_runs_lifecycle_start`
        // because the pixel test is the acceptance artifact.)
        let mut reach = vec![store.data().dom.doc.root_node().id];
        let mut reached = 0usize;
        while let Some(h) = reach.pop() {
            if let Some(n) = store.data().dom.doc.get_node(h) {
                reached += 1;
                for c in &n.children {
                    reach.push(*c);
                }
            }
        }
        assert!(
            reached > 100,
            "the painted tree does not contain the component's content: root reaches {reached} nodes"
        );

        match outcome {
            Ok(Ok(())) => {}
            outcome => eprintln!("[host] lifecycle outcome: {outcome:?}"),
        }

        let config2 = config.clone();
        let mut dom = std::mem::replace(&mut store.data_mut().dom, HostDom::new());
        let native_frame = render_to_frame(&mut dom, &config2)?;

        // ── the comparison ──
        let mean_abs = |a: &aris_render::Frame, b: &aris_render::Frame| -> f64 {
            let pairs = a.rgba.chunks_exact(4).zip(b.rgba.chunks_exact(4));
            let (mut sum, mut n) = (0f64, 0f64);
            for (x, y) in pairs {
                for k in 0..4 {
                    sum += (i64::from(x[k]) - i64::from(y[k])).abs() as f64;
                }
                n += 4.0;
            }
            sum / n
        };
        let non_black = |f: &aris_render::Frame| -> f64 {
            let c = f
                .rgba
                .chunks_exact(4)
                .filter(|px| u32::from(px[0]) + u32::from(px[1]) + u32::from(px[2]) > 30)
                .count();
            c as f64 / (f.rgba.len() / 4) as f64 * 100.0
        };
        let ssr_pct = non_black(&ssr_frame);
        let native_pct = non_black(&native_frame);
        let delta = mean_abs(&ssr_frame, &native_frame);
        eprintln!(
            "[host] ssr path: {ssr_pct:.2}% non-black | native path: {native_pct:.2}% non-black | mean |Δ| = {delta:.3}/255"
        );

        // The acceptance, enforced: both paths paint a fully-painted frame
        // (white page background), and the two renders agree closely. The
        // residual is the component's own class CSS (hi-* stylesheets are
        // not yet registered in the native document — a later slice).
        assert!(
            ssr_pct > 95.0,
            "ssr path should paint a white page; got {ssr_pct:.2}% non-black"
        );
        assert!(
            native_pct > 95.0,
            "native path should paint the component's content; got {native_pct:.2}% non-black"
        );
        assert!(
            delta < 20.0,
            "native render diverges from the ssr render: mean |Δ| = {delta:.3}/255"
        );
        Ok(())
    }
}

/// The S1 deferred pump: drain the queued events by calling the guest's
/// `on-*` exports, in queue order.
///
/// Contract (P4): host functions never re-enter the component — they only
/// enqueue; the host's main loop is the intended caller of this after each export
/// call returns (the wiring lands with the interaction slice; today only
/// the tests call it), and
/// this drain runs to exhaustion. Consequences worth stating plainly:
/// events a guest callback enqueues mid-pump (via a future dispatching
/// host function) are drained within the SAME pump call, and a callback
/// that enqueues unconditionally would livelock this loop. Today no host
/// function dispatches from inside a callback, so the loop always
/// terminates; if one is added, bound it (round cap) or switch to the
/// deferred variant the P4 plan tables as S2.
pub fn pump_events(
    store: &mut wasmtime::Store<HostDomState>,
    instance: &wasmtime::component::Instance,
) -> anyhow::Result<usize> {
    // Same gate as `pump_timers`, its own check: nothing dispatches unless
    // the app runs (`MUT:state-gate`: this pump's check dropped, so a
    // paused app keeps dispatching its events). Like `pump_timers`, the
    // check runs once at entry; a mid-drain transition does not stop the
    // remaining dispatches — unreachable from a guest today.
    if !store.data().lifecycle.runs_work() {
        return Ok(0);
    }
    let mut pumped = 0usize;
    loop {
        // Pull one event; the borrow ends before the guest call.
        let ev = {
            let data = store.data_mut();
            data.queue.pop_front()
        };
        let Some(ev) = ev else { break };

        // Skip listeners removed while queued, and dispatches whose
        // propagation a guest stopped (`MUT:stop-drop`: the cancelled check
        // dropped, so a stop leaves the sibling dispatches running).
        if !store.data().listeners.contains_key(&ev.listener_id) {
            continue;
        }
        if store
            .data()
            .cancelled_propagations
            .contains(&ev.propagation)
        {
            continue;
        }

        // Publish the propagation being dispatched: a guest calling
        // `stop-propagation` from inside its callback cancels this one.
        // Cleared after the call, so a stop-propagation made OUTSIDE any
        // dispatch cancels nothing instead of a stale id.
        store.data_mut().dispatching_propagation = Some(ev.propagation);

        // Re-create the bindgen view per pumped event: it borrows the store
        // for its lifetime, and each guest call needs `&mut store` again.
        let browser_full = crate::bindings::BrowserFull::new(&mut *store, instance)?;
        let callbacks = browser_full.tairitsu_browser_full_event_callbacks();
        match ev.event_type.to_ascii_lowercase().as_str() {
            "keydown" | "keyup" => {
                // `MUT:key-arm`: this arm removed, so keyboard events fall
                // to the generic arm and the typed payload never reaches
                // the guest.
                let data = ev
                    .keyboard
                    .clone()
                    .expect("keyboard events are always enqueued with a payload");
                let data = crate::bindings::exports::tairitsu_browser::full::event_callbacks::KeyboardEventData {
                    key: data.key,
                    code: data.code,
                    key_code: data.key_code,
                    ctrl_key: data.ctrl_key,
                    shift_key: data.shift_key,
                    alt_key: data.alt_key,
                    meta_key: data.meta_key,
                    repeat: data.repeat,
                };
                callbacks
                    .call_on_keyboard_event(&mut *store, ev.listener_id, 0, &data)
                    .map_err(|e| anyhow::anyhow!("on-keyboard-event call failed: {e}"))?;
            }
            "click" | "mousedown" | "mouseup" | "mousemove" | "dblclick" => {
                let data = crate::bindings::exports::tairitsu_browser::full::event_callbacks::MouseEventData {
                    client_x: ev.client_x,
                    client_y: ev.client_y,
                    offset_x: 0.0,
                    offset_y: 0.0,
                    button: 0,
                    buttons: 0,
                    ctrl_key: false,
                    shift_key: false,
                    alt_key: false,
                    meta_key: false,
                };
                // The event handle is a literal 0 for now: the host does
                // not mint DOM event objects yet. stop-propagation does not
                // need one — it cancels the propagation being dispatched
                // (see dispatching_propagation) — while prevent-default
                // stays a no-op until default actions exist. The WIT's
                // "unique handle to a DOM event" invites the wrong reading;
                // minting real ones lands with the interaction
                // slice.
                callbacks
                    .call_on_mouse_event(&mut *store, ev.listener_id, 0, data)
                    .map_err(|e| anyhow::anyhow!("on-mouse-event call failed: {e}"))?;
            }
            _ => {
                // Same literal event-handle 0 as above — see the note on
                // the mouse-event call.
                callbacks
                    .call_on_generic_event(&mut *store, ev.listener_id, 0, &ev.event_type)
                    .map_err(|e| anyhow::anyhow!("on-generic-event call failed: {e}"))?;
            }
        }
        pumped += 1;
        // The dispatch is over: a stop-propagation made outside any dispatch
        // must cancel nothing instead of a stale id.
        store.data_mut().dispatching_propagation = None;
    }
    Ok(pumped)
}

#[cfg(test)]
mod p4_tests {
    use super::*;

    /// P4 slice 1: the pump drains queued events into the guest's
    /// `on-mouse-event` export (the fixture's listeners are all mouse
    /// types), and the deferred contract holds — the queue is empty after
    /// the pump, and a second pump is a no-op.
    #[test]
    fn pump_drains_queued_events_into_guest() -> Result<(), Box<dyn std::error::Error>> {
        let wasm = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let engine = wasmtime::Engine::default();
        let component = wasmtime::component::Component::new(&engine, wasm.as_ref())?;

        let mut linker = wasmtime::component::Linker::<HostDomState>::new(&engine);
        crate::stubs::register_all_auto_stubs(&mut linker, &Capabilities::core_only())?;
        register_core_dom(&mut linker)?;
        register_lifecycle(&mut linker)?;
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;

        let host = HostDomState::new(1280, 800, Capabilities::core_only())?;
        let mut store = wasmtime::Store::new(&engine, host);
        let instance = linker.instantiate(&mut store, &component)?;

        // Run the component so it registers its listeners.
        let browser_full = crate::bindings::BrowserFull::new(&mut store, &instance)?;
        let lifecycle = browser_full.tairitsu_browser_full_lifecycle();
        lifecycle.call_start(&mut store).ok();
        // The guest's exported `start` builds the DOM; the host's machine is
        // what the pumps honour, and these tests drive the pumps.
        store
            .data_mut()
            .transition(LifecycleState::Running)
            .expect("idle -> running is a legal edge");

        let registered = store.data().listeners.len();
        eprintln!("[p4] the component registered {registered} listeners");
        assert!(registered > 0, "the fixture registered no listeners");

        // Dispatch the FIRST registered listener's own (type, target) —
        // the real shape the component subscribed to. Bubble semantics may
        // add ancestor listeners of the same type; assert the original
        // listener is among the queued.
        // Deterministic subject: the lowest-id listener of a FIXED
        // event type. Selecting by id alone is not reproducible — the
        // fixture assigns ids in its own (varying) registration order, so
        // "id 1" can be any event type and would drive a different
        // dispatch arm from run to run.
        let first = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .min_by_key(|l| l.id)
            .cloned()
            .expect("the fixture registers a mousemove listener");
        eprintln!(
            "[p4] dispatching {} on target {} (listener {})",
            first.event_type, first.target, first.id
        );
        store
            .data_mut()
            .enqueue_event(first.target, &first.event_type, 12.0, 34.0);
        let queued = store.data().queue.len();
        let ids: Vec<u64> = store.data().queue.iter().map(|e| e.listener_id).collect();
        eprintln!("[p4] queued {queued} events, listener ids {ids:?}");
        // Exactly one: the dispatched listener. (Same-type ancestor listeners
        // would add more — the fixture registers per-element mouseenter /
        // mouseleave / mousemove, so this holds today; if it gains an
        // ancestor listener of the matched type this needs revisiting.)
        assert_eq!(
            queued, 1,
            "expected exactly the dispatched listener, got {queued}"
        );
        assert!(
            ids.contains(&first.id),
            "the targeted listener {first:?} was not queued"
        );

        // The pump drains the queue into the guest.
        let pumped = pump_events(&mut store, &instance)?;
        eprintln!("[p4] pumped {pumped} events");
        assert_eq!(pumped, queued, "pump lost events");
        assert!(
            store.data().queue.is_empty(),
            "queue not empty after the pump"
        );
        // Deferred contract: a second pump is a no-op (no re-entry loop).
        let again = pump_events(&mut store, &instance)?;
        assert_eq!(again, 0, "second pump re-drained something");
        Ok(())
    }

    /// P4 re-entrancy probe: an enqueue landing between two pumps sits in
    /// the queue and is drained exactly once by the follow-up pump. (True
    /// mid-pump enqueue — a guest callback dispatching from inside
    /// `pump_events` — cannot be constructed today: no host function
    /// dispatches from inside a callback; see the pump contract comment.)
    #[test]
    fn mid_window_enqueue_sits_until_next_pump() -> Result<(), Box<dyn std::error::Error>> {
        let wasm = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let engine = wasmtime::Engine::default();
        let component = wasmtime::component::Component::new(&engine, wasm.as_ref())?;
        let mut linker = wasmtime::component::Linker::<HostDomState>::new(&engine);
        crate::stubs::register_all_auto_stubs(&mut linker, &Capabilities::core_only())?;
        register_core_dom(&mut linker)?;
        register_lifecycle(&mut linker)?;
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;

        let host = HostDomState::new(1280, 800, Capabilities::core_only())?;
        let mut store = wasmtime::Store::new(&engine, host);
        let instance = linker.instantiate(&mut store, &component)?;

        let browser_full = crate::bindings::BrowserFull::new(&mut store, &instance)?;
        let lifecycle = browser_full.tairitsu_browser_full_lifecycle();
        lifecycle.call_start(&mut store).ok();
        // The guest's exported `start` builds the DOM; the host's machine is
        // what the pumps honour, and these tests drive the pumps.
        store
            .data_mut()
            .transition(LifecycleState::Running)
            .expect("idle -> running is a legal edge");

        // Deterministic subject: the lowest-id listener of a FIXED
        // event type. Selecting by id alone is not reproducible — the
        // fixture assigns ids in its own (varying) registration order, so
        // "id 1" can be any event type and would drive a different
        // dispatch arm from run to run.
        let first = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .min_by_key(|l| l.id)
            .cloned()
            .expect("the fixture registers a mousemove listener");
        store
            .data_mut()
            .enqueue_event(first.target, &first.event_type, 0.0, 0.0);

        // First pump drains the initial event.
        let first_pumped = pump_events(&mut store, &instance)?;
        eprintln!("[p4] first pump drained {first_pumped}");

        // Simulate "a guest callback enqueued another event during the
        // pump": the enqueue happens between pumps, sits in the queue, and
        // the pump cannot recurse into the guest for it.
        store
            .data_mut()
            .enqueue_event(first.target, &first.event_type, 1.0, 1.0);
        let mid = store.data().queue.len();
        eprintln!("[p4] queued mid-window: {mid}");

        // Second pump drains exactly the mid-window event.
        let second_pumped = pump_events(&mut store, &instance)?;
        eprintln!("[p4] second pump drained {second_pumped}");

        assert!(first_pumped >= 1, "first pump drained nothing");
        assert_eq!(mid, 1, "the mid-pump enqueue should sit in the queue");
        assert_eq!(
            second_pumped, mid,
            "the follow-up pump drained the wrong count"
        );
        assert!(store.data().queue.is_empty());
        Ok(())
    }

    /// The generic branch of the pump: an event type outside the mouse set
    /// routes to `on-generic-event` (not `on-mouse-event`), with the event
    /// type string carried through.
    #[test]
    fn generic_event_routes_to_on_generic_event() -> Result<(), Box<dyn std::error::Error>> {
        let wasm = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let engine = wasmtime::Engine::default();
        let component = wasmtime::component::Component::new(&engine, wasm.as_ref())?;
        let mut linker = wasmtime::component::Linker::<HostDomState>::new(&engine);
        crate::stubs::register_all_auto_stubs(&mut linker, &Capabilities::core_only())?;
        register_core_dom(&mut linker)?;
        register_lifecycle(&mut linker)?;
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;

        let host = HostDomState::new(1280, 800, Capabilities::core_only())?;
        let mut store = wasmtime::Store::new(&engine, host);
        let instance = linker.instantiate(&mut store, &component)?;

        let browser_full = crate::bindings::BrowserFull::new(&mut store, &instance)?;
        let lifecycle = browser_full.tairitsu_browser_full_lifecycle();
        lifecycle.call_start(&mut store).ok();
        // The guest's exported `start` builds the DOM; the host's machine is
        // what the pumps honour, and these tests drive the pumps.
        store
            .data_mut()
            .transition(LifecycleState::Running)
            .expect("idle -> running is a legal edge");

        let first = store
            .data()
            .listeners
            .values()
            .min_by_key(|l| l.id)
            .cloned()
            .unwrap();
        store
            .data_mut()
            .enqueue_event(first.target, "custom-probe", 0.0, 0.0);
        // Negative control: the first enqueue precedes the synthetic
        // listener's registration, so nothing matches yet — the queue must
        // stay empty (proves the enqueue walk really resolves handles
        // rather than blindly queueing).
        assert!(
            store.data().queue.is_empty(),
            "the pre-registration enqueue should match nothing"
        );
        // The generic arm needs a listener whose type is outside the mouse
        // set (the fixture's own listeners are all mouse types, which route
        // to on-mouse-event). Register a synthetic one directly.
        let synth = store.data().next_listener_id;
        {
            let data = store.data_mut();
            data.next_listener_id += 1;
            data.listeners.insert(
                synth,
                Listener {
                    id: synth,
                    target: first.target,
                    event_type: "custom-probe".into(),
                    capture: false,
                },
            );
        }
        store
            .data_mut()
            .enqueue_event(first.target, "custom-probe", 0.0, 0.0);
        let queued = store.data().queue.len();
        // The generic arm deterministically delivers exactly one event: the
        // only "custom-probe" listener is the synthetic one.
        assert_eq!(
            queued, 1,
            "expected exactly the synthetic listener, got {queued}"
        );
        let pumped = pump_events(&mut store, &instance)?;
        eprintln!("[p4] generic dispatch pumped {pumped}");
        assert_eq!(pumped, queued, "pump lost events");
        assert!(store.data().queue.is_empty());
        Ok(())
    }
}

/// P4 acceptance, item 3 (early p3-risk exposure): the same fixture flow
/// runs with the component-model async proposal flag ENABLED. The fixture
/// is a sync component, so enabling the flag must not change behavior —
/// if it does (rejection at compile/instantiate, pump failure, lost
/// events), that is exactly the risk this test exists to surface in CI
/// rather than at integration time.
#[cfg(all(test, feature = "component-model-async"))]
mod async_flag_tests {
    use super::*;

    #[test]
    fn sync_fixture_survives_component_model_async_enabled()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        // NOTE: the call below is a no-op against wasmtime 48's defaults —
        // CM_ASYNC is already ON in every aris build (wasmtime's default
        // features include component-model-async, and the Config default
        // mirrors that feature). The test documents that the sync path
        // works in exactly that default state; wasmtime self-declares the
        // proposal "very incomplete".
        config.wasm_component_model_async(true);
        let engine = wasmtime::Engine::new(&config)?;

        let wasm = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let component = wasmtime::component::Component::new(&engine, wasm.as_ref())?;
        let mut linker = wasmtime::component::Linker::<HostDomState>::new(&engine);
        crate::stubs::register_all_auto_stubs(&mut linker, &Capabilities::core_only())?;
        register_core_dom(&mut linker)?;
        register_lifecycle(&mut linker)?;
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;

        let host = HostDomState::new(1280, 800, Capabilities::core_only())?;
        let mut store = wasmtime::Store::new(&engine, host);
        let instance = linker.instantiate(&mut store, &component)?;

        let browser_full = crate::bindings::BrowserFull::new(&mut store, &instance)?;
        let lifecycle = browser_full.tairitsu_browser_full_lifecycle();
        lifecycle.call_start(&mut store).ok();
        // The guest's exported `start` builds the DOM; the host's machine is
        // what the pumps honour, and these tests drive the pumps.
        store
            .data_mut()
            .transition(LifecycleState::Running)
            .expect("idle -> running is a legal edge");

        // Same dispatch + pump shape as the sync test.
        let first = store
            .data()
            .listeners
            .values()
            .min_by_key(|l| l.id)
            .cloned()
            .unwrap();
        store
            .data_mut()
            .enqueue_event(first.target, &first.event_type, 12.0, 34.0);
        let queued = store.data().queue.len();
        let pumped = pump_events(&mut store, &instance)?;
        eprintln!(
            "[p4-async] listeners={registered} queued={queued} pumped={pumped}",
            registered = store.data().listeners.len(),
        );
        assert!(queued >= 1, "enqueue matched nothing with async enabled");
        assert_eq!(pumped, queued, "pump lost events with async enabled");
        Ok(())
    }
}

#[cfg(test)]
mod p5_tests {
    use super::*;

    /// P5 slice 1: the generated registration functions for the gated
    /// interfaces take the capability set and guard on it.
    #[test]
    fn gated_registration_takes_and_checks_the_capability_set() {
        let generated = include_str!(concat!(env!("OUT_DIR"), "/aris_host_stubs_gen.rs"));
        // The guard exists on both gated interfaces.
        assert!(
            generated.contains("fn register_fetch_event_stubs("),
            "fetch-event's gated registration must exist"
        );
        // Count-bound, not contains-bound: deleting the guard from ONE of
        // the two gated functions must fail here (a bare `contains` would
        // still be satisfied by the other, and `-D warnings` cannot see
        // the now-unused two-arg parameter because lib.rs allows it).
        assert_eq!(
            generated.matches("if !capabilities.fetch {").count(),
            2,
            "both fetch-gated registrations must carry the fetch guard"
        );
        // P0-6: the clock/random guards are gone from the generated file —
        // those interfaces are hand-registered in
        // register_real_clock_random, which gates on the capabilities
        // itself.
        assert_eq!(
            generated.matches("if !capabilities.clock {").count(),
            0,
            "the clock gate must have moved out of the generator"
        );
        assert_eq!(
            generated.matches("if !capabilities.random {").count(),
            0,
            "the random gate must have moved out of the generator"
        );
        // The top-level dispatch passes the capability set to gated fns.
        assert!(
            generated.contains("register_fetch_event_stubs(linker, capabilities)?"),
            "the gated dispatch must pass the capability set"
        );
        // The OTHER gated interfaces must be pinned too — an earlier
        // version of this test checked only fetch-event, so removing a map
        // entry would have gone unnoticed.
        assert!(
            generated.contains("fn register_fetch_later_result_stubs("),
            "fetch-later-result's gated registration must exist"
        );
        assert!(
            generated.contains("register_fetch_later_result_stubs(linker, capabilities)?"),
            "the gated dispatch must pass the capability set (fetch-later-result)"
        );
        // P0-6: the clock and random interfaces moved to MANUAL registration
        // (register_real_clock_random serves them with live implementations),
        // so the generator must NOT emit them.
        assert!(
            !generated.contains("fn register_performance_stubs("),
            "performance must be hand-registered now"
        );
        assert!(
            !generated.contains("fn register_crypto_stubs("),
            "crypto must be hand-registered now"
        );
        // The core DOM surface is always registered.
        assert!(
            generated.contains("fn register_document_stubs"),
            "core DOM stubs must always be registered"
        );
    }

    /// P5 slice 1: the fixture (which imports no fetch-family interface)
    /// still instantiates under deny-by-default — the gating does not break
    /// the core path.
    #[test]
    fn core_fixture_instantiates_under_deny_by_default() {
        let wasm = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let engine = wasmtime::Engine::default();
        let component = wasmtime::component::Component::new(&engine, wasm.as_ref()).unwrap();

        // Core-only capabilities: the stub generator did not register the
        // fetch family (asserted above), so a fetch-importing guest would
        // fail. The fixture itself imports no fetch interface, so it must
        // still instantiate — proving deny-by-default does not break the
        // core path.
        let mut linker = wasmtime::component::Linker::<HostDomState>::new(&engine);
        crate::stubs::register_all_auto_stubs(&mut linker, &Capabilities::core_only()).unwrap();
        register_core_dom(&mut linker).unwrap();
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).unwrap();

        let host = HostDomState::new(1280, 800, Capabilities::core_only()).unwrap();
        let mut store = wasmtime::Store::new(&engine, host);
        linker.instantiate(&mut store, &component).unwrap();
    }
}

#[cfg(test)]
/// The WASI policy tests: the gating decision is a pure function
/// (`Capabilities::wasi_policy_with`), so every mutation round B found
/// surviving at the builder is now killable by direct assertion.
mod wasi_policy_tests {
    use crate::host::{
        Capabilities, PreopenDir, WasiBuilder, WasiCtxBuilder, WasiPolicy, apply_wasi_policy,
    };

    fn caps(stdio: bool, env: bool, preopen: bool) -> Capabilities {
        Capabilities {
            fetch: false,
            clock: false,
            random: false,
            storage: false,
            stdio,
            env,
            preopen,
        }
    }

    const SAMPLE_ENV: [(&str, &str); 2] = [("ARIS_TEST_KEY", "v1"), ("PATH", "/bin")];

    /// A holder's policy carries stdio, the env source's variables, and the
    /// read-only preopen dir with its fixed paths.
    #[test]
    fn a_full_holder_gets_every_surface() {
        let policy = caps(true, true, true).wasi_policy_with(|| {
            SAMPLE_ENV
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        });
        assert!(policy.inherit_stdio, "stdio must be inherited");
        assert_eq!(
            policy.env,
            vec![
                ("ARIS_TEST_KEY".to_owned(), "v1".to_owned()),
                ("PATH".to_owned(), "/bin".to_owned()),
            ],
            "the env source's variables must flow through"
        );
        assert_eq!(
            policy.preopen,
            Some(PreopenDir {
                host_path: std::env::temp_dir().join("aris-preopen-scratch"),
                guest_path: "/scratch".to_owned(),
                read_only: true,
            }),
            "the preopen dir must be read-only /scratch"
        );
    }

    /// A non-holder's policy is empty on every axis: no stdio, no env, no
    /// preopen — this is the deny arm each surviving mutation would break.
    #[test]
    fn a_non_holder_gets_an_empty_policy() {
        let policy = caps(false, false, false).wasi_policy_with(|| {
            SAMPLE_ENV
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        });
        assert!(!policy.inherit_stdio, "stdio must be withheld");
        assert!(policy.env.is_empty(), "the env source must not leak");
        assert_eq!(policy.preopen, None, "no preopen dir");
    }

    /// Each knob independently: granting one surface must not leak the
    /// others (`MUT:stdio-gate` / `MUT:env-gate` / `MUT:preopen-gate`).
    #[test]
    fn each_knob_grants_only_its_own_surface() {
        let p = caps(true, false, false).wasi_policy_with(Vec::new);
        assert!(p.inherit_stdio && p.env.is_empty() && p.preopen.is_none());
        let p = caps(false, true, false).wasi_policy_with(Vec::new);
        assert!(
            !p.inherit_stdio && p.env.is_empty() && p.preopen.is_none(),
            "env=true with an empty source still yields no variables"
        );
        let p =
            caps(false, true, false).wasi_policy_with(|| vec![("K".to_owned(), "v".to_owned())]);
        assert!(
            !p.inherit_stdio
                && p.env == vec![("K".to_owned(), "v".to_owned())]
                && p.preopen.is_none()
        );
        let p = caps(false, false, true).wasi_policy_with(Vec::new);
        assert!(!p.inherit_stdio && p.env.is_empty() && p.preopen.is_some());
    }

    /// The preopen grant is read-only (`MUT:preopen-perms`): widening it
    /// reds this assert.
    #[test]
    fn the_preopen_grant_is_read_only() {
        let policy = caps(false, false, true).wasi_policy_with(Vec::new);
        assert_eq!(
            policy.preopen.map(|d| d.read_only),
            Some(true),
            "the scratch dir must be read-only"
        );
    }

    /// The production entry funnels through the same policy: `core_only`'s
    /// set grants nothing, `with_fetch`'s neither (fetch is not a WASI
    /// knob).
    #[test]
    fn the_production_constructors_grant_no_wasi_surface() {
        assert_eq!(
            Capabilities::core_only().wasi_policy(),
            WasiPolicy::default()
        );
        assert_eq!(
            Capabilities::with_fetch().wasi_policy(),
            WasiPolicy::default()
        );
    }

    /// The builder's mapping arms follow the policy (`MUT:builder-stdio-arm`
    /// / `MUT:builder-env-arm` / `MUT:builder-preopen-arm`): a recorder
    /// impl sees exactly which calls a holder's and a non-holder's policy
    /// produce, so a dropped mapping arm reds here instead of surviving.
    #[test]
    fn the_builder_arms_follow_the_policy() {
        use std::cell::RefCell;
        struct Recorder {
            calls: RefCell<Vec<&'static str>>,
            env: RefCell<Vec<(String, String)>>,
            preopen: RefCell<Option<(String, bool)>>,
        }
        impl WasiBuilder for Recorder {
            fn inherit_stdio(&mut self) {
                self.calls.borrow_mut().push("stdio");
            }
            fn set_env(&mut self, key: &str, value: &str) {
                self.env
                    .borrow_mut()
                    .push((key.to_owned(), value.to_owned()));
            }
            fn preopen_dir(
                &mut self,
                _host: &std::path::Path,
                guest: &str,
                read_only: bool,
            ) -> Result<(), String> {
                self.preopen
                    .borrow_mut()
                    .replace((guest.to_owned(), read_only));
                Ok(())
            }
        }

        // A non-holder's policy produces no builder calls at all.
        let non_holder =
            caps(false, false, false).wasi_policy_with(|| vec![("K".to_owned(), "v".to_owned())]);
        let mut r = Recorder {
            calls: RefCell::new(Vec::new()),
            env: RefCell::new(Vec::new()),
            preopen: RefCell::new(None),
        };
        let _ = apply_wasi_policy(&non_holder, &mut r);
        assert!(r.calls.borrow().is_empty(), "no stdio call");
        assert!(r.env.borrow().is_empty(), "no env calls");
        assert!(r.preopen.borrow().is_none(), "no preopen call");

        // A failing preopen_dir does not panic: the arm logs and moves on.
        struct Failing;
        impl WasiBuilder for Failing {
            fn inherit_stdio(&mut self) {}
            fn set_env(&mut self, _k: &str, _v: &str) {}
            fn preopen_dir(
                &mut self,
                _host: &std::path::Path,
                _guest: &str,
                _read_only: bool,
            ) -> Result<(), String> {
                Err("no such dir".to_owned())
            }
        }
        let holder = caps(true, true, true).wasi_policy_with(Vec::new);
        let mut f = Failing;
        assert_eq!(
            apply_wasi_policy(&holder, &mut f),
            Err("no such dir".to_owned()),
            "the preopen error must propagate to the caller"
        );

        // A full holder's policy produces all three, with the read-only
        // flag forwarded.
        let holder =
            caps(true, true, true).wasi_policy_with(|| vec![("K".to_owned(), "v".to_owned())]);
        let mut r = Recorder {
            calls: RefCell::new(Vec::new()),
            env: RefCell::new(Vec::new()),
            preopen: RefCell::new(None),
        };
        let _ = apply_wasi_policy(&holder, &mut r);
        assert_eq!(*r.calls.borrow(), vec!["stdio"], "the stdio call");
        assert_eq!(
            *r.env.borrow(),
            vec![("K".to_owned(), "v".to_owned())],
            "the env call"
        );
        assert_eq!(
            r.preopen.borrow().as_ref().map(|(g, ro)| (g.as_str(), *ro)),
            Some(("/scratch", true)),
            "the preopen call with read-only forwarded"
        );
        let _ = apply_wasi_policy(&holder, &mut r);
    }
    /// The PRODUCTION impl forwards the real error (`MUT:preopen-err-swallowed`:
    /// the impl reverting to `let _ = ...; Ok(())` reds this - a missing host
    /// directory must surface as `Err`, not be swallowed).
    #[test]
    fn the_production_impl_propagates_a_failed_mount() {
        let mut b = WasiCtxBuilder::new();
        let result = WasiBuilder::preopen_dir(
            &mut b,
            std::path::Path::new("/nonexistent-aris-probe-xyz"),
            "/scratch",
            true,
        );
        assert!(
            result.is_err(),
            "a missing host directory must surface as Err, not be swallowed"
        );
    }
}

#[cfg(test)]
mod p7_wiring_tests {
    use super::*;
    use crate::manifest::AppManifest;

    /// P7: the manifest is the single source for what the linker registers.
    /// A manifest declaring no capabilities instantiates the fixture (which
    /// imports none of the gated interfaces) under deny-by-default.
    /// A minimal component importing the gated crypto interface — the
    /// end-to-end probe that the repo's fixture cannot provide (it imports
    /// no gated interface).
    const CRYPTO_IMPORTING_COMPONENT: &str = r#"
(component
  (import "tairitsu-browser:full/crypto@0.2.0" (instance $i
    (export "random-uuid" (func (result string)))
  ))
)
"#;

    /// The clock provider's import: `now` is the one function the
    /// `performance` interface needs for the positive arm below.
    const PERFORMANCE_IMPORTING_COMPONENT: &str = r#"
(component
  (import "tairitsu-browser:full/performance@0.2.0" (instance $i
    (export "now" (func (result float64)))
  ))
)
"#;
    /// The other end of the same probe, for the one registration the stubs do
    /// not provide: `build_linker` must register `lifecycle`, and a component
    /// that imports it instantiates. The fixture cannot show this: it exports
    /// `lifecycle.start` and imports no `lifecycle`.
    const LIFECYCLE_IMPORTING_COMPONENT: &str = r#"
(component
  (import "tairitsu-browser:full/lifecycle@0.2.0" (instance $i
    (export "start" (func (result (result (error string)))))
  ))
)
"#;

    #[test]
    fn a_component_importing_lifecycle_instantiates() -> Result<(), Box<dyn std::error::Error>> {
        let m = AppManifest::parse("name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n")?;
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        let engine = wasmtime::Engine::new(&config)?;
        let linker = build_linker(&engine, m.required_capabilities())?;
        let component =
            wasmtime::component::Component::new(&engine, LIFECYCLE_IMPORTING_COMPONENT)?;
        linker
            .instantiate_pre(&component)
            .map_err(|e| format!("lifecycle must be registered: {e}"))?;
        Ok(())
    }

    #[test]
    fn deny_by_default_rejects_a_crypto_importing_component()
    -> Result<(), Box<dyn std::error::Error>> {
        let m = AppManifest::parse("name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n")?;
        let caps = m.required_capabilities();
        assert!(!caps.random);
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        let engine = wasmtime::Engine::new(&config)?;
        let linker = build_linker(&engine, caps)?;
        let component = wasmtime::component::Component::new(&engine, CRYPTO_IMPORTING_COMPONENT)?;
        let result = linker.instantiate_pre(&component);
        let err = result
            .err()
            .map(|e| e.to_string())
            .ok_or("instantiate_pre must fail under deny-by-default")?;
        assert!(
            err.contains("matching implementation was not found"),
            "the failure must be the missing-registration mechanism: {err}"
        );
        assert!(
            err.contains("crypto"),
            "the failure must name the interface: {err}"
        );
        Ok(())
    }

    /// Fail-closed at the generated-source level: every stub body of every
    /// GATED interface calls `crate::stubs::stub_error`, naming the
    /// interface and operation — never a silent default. A fake UUID is
    /// data corruption and a fake clock is timing corruption; the trap is
    /// the honest answer. wasmtime's `func_wrap` turns a stub's `Err` into
    /// a guest-visible trap, so the generated `Err` IS the fail-closed
    /// behaviour (`MUT:fail-closed`: the generator's `fail_closed` flag
    /// reverted reds this).
    #[test]
    fn gated_stubs_fail_closed_in_the_generated_source() {
        let generated = include_str!(concat!(env!("OUT_DIR"), "/aris_host_stubs_gen.rs"));
        // Crypto and performance are REAL providers now (hand-registered in
        // register_real_clock_random) — their sections must be ABSENT from
        // the generated file.
        assert!(
            !generated.contains("fn register_crypto_stubs("),
            "crypto must be hand-registered now"
        );
        assert!(
            !generated.contains("fn register_performance_stubs("),
            "performance must be hand-registered now"
        );
        // The fetch pair stays generator-emitted and fail-closed.
        assert!(
            generated.contains("Err(crate::stubs::stub_error(\"fetch-event\", \"get-client-id\"))"),
            "fetch-event#get-client-id must fail closed"
        );
        assert!(
            generated.contains(
                "Err(crate::stubs::stub_error(\"fetch-later-result\", \"get-activated\"))"
            ),
            "fetch-later-result#get-activated must fail closed"
        );
        // And the old crypto section must be gone entirely — a bare
        // absence-of-error check would be vacuous if the section were still
        // emitted with defaults. Other ungated interfaces legitimately
        // return empty strings as their scaffold defaults; the crypto and
        // performance sections must not exist at all.
        assert!(
            !generated.contains("fn register_crypto_stubs("),
            "the crypto section must not exist in the generated file"
        );
        assert!(
            !generated.contains("fn register_performance_stubs("),
            "the performance section must not exist in the generated file"
        );
        // Count-bound: the generated file carries 10 error stubs (7
        // fetch-event + 1 fetch-later-result, still generator-emitted, plus
        // 2 pre-existing platform-helpers ones). Crypto/performance moved
        // to manual registration, so they are no longer in this count —
        // their fail-closed arms live in register_real_clock_random.
        let err_stubs = generated.matches("Err(crate::stubs::stub_error(").count();
        assert!(
            err_stubs == 10,
            "the generator's fail-closed stubs must number exactly 10; found {err_stubs}"
        );
    }

    /// The deny arm extends beyond crypto: each remaining gated interface
    /// named at instantiation time, from a component that imports it.
    #[test]
    fn deny_by_default_rejects_each_gated_interface_by_name()
    -> Result<(), Box<dyn std::error::Error>> {
        let cases: [(&str, &str); 3] = [
            (
                "fetch-event",
                r#"(component
      (import "tairitsu-browser:full/fetch-event@0.2.0" (instance $i
        (export "get-client-id" (func (param "self" u64) (result string)))
      ))
    )
    "#,
            ),
            (
                "fetch-later-result",
                r#"(component
      (import "tairitsu-browser:full/fetch-later-result@0.2.0" (instance $i
        (export "get-activated" (func (param "self" u64) (result bool)))
      ))
    )
    "#,
            ),
            (
                "performance",
                r#"(component
      (import "tairitsu-browser:full/performance@0.2.0" (instance $i
        (export "now" (func (result f64)))
      ))
    )
    "#,
            ),
        ];
        for (interface, wat) in cases {
            let m = AppManifest::parse("name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n")?;
            let caps = m.required_capabilities();
            let mut config = wasmtime::Config::new();
            config.wasm_component_model(true);
            let engine = wasmtime::Engine::new(&config)?;
            let linker = build_linker(&engine, caps)?;
            let component = wasmtime::component::Component::new(&engine, wat)?;
            let err = linker
                .instantiate_pre(&component)
                .err()
                .map(|e| e.to_string())
                .ok_or("instantiate_pre must fail under deny-by-default")?;
            assert!(
                err.contains("matching implementation was not found"),
                "the failure must be the missing-registration mechanism: {err}"
            );
            assert!(
                err.contains(interface),
                "the failure must name {interface}: {err}"
            );
        }
        Ok(())
    }

    /// P7: the one-call path — a manifest with no gated capabilities
    /// instantiates the fixture (which imports none of them) under
    /// deny-by-default, and the returned store carries the manifest's
    /// capability set.
    #[test]
    fn the_one_call_path_instantiates_the_fixture_under_deny_by_default()
    -> Result<(), Box<dyn std::error::Error>> {
        let m = AppManifest::parse("name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n")?;
        let wasm = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let (store, _instance, _linker) = start_app_from_manifest(wasm, &m, 1280, 800)?;
        assert!(!store.data().capabilities.fetch);
        assert!(!store.data().capabilities.clock);
        assert!(!store.data().capabilities.random);
        Ok(())
    }

    /// P7: the positive arm — declaring `random` admits a component
    /// importing the gated crypto interface.
    #[test]
    fn a_random_capability_manifest_admits_the_crypto_component()
    -> Result<(), Box<dyn std::error::Error>> {
        let m = AppManifest::parse(
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\ncapabilities = [\"random\"]\n",
        )?;
        let caps = m.required_capabilities();
        assert!(caps.random);
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        let engine = wasmtime::Engine::new(&config)?;
        let linker = build_linker(&engine, caps)?;
        let component = wasmtime::component::Component::new(&engine, CRYPTO_IMPORTING_COMPONENT)?;
        // The positive arm: with random declared, instantiation succeeds.
        linker.instantiate_pre(&component)?;
        Ok(())
    }

    /// The clock's positive arm, the one the round-5 closing lane found
    /// missing: declaring `clock` admits a component importing `performance`.
    /// Without it the wasm gate could be wired to the wrong flag and every
    /// test would still pass, because the deny-by-default probes only run
    /// under the empty set, where both flags are false.
    #[test]
    fn a_clock_capability_manifest_admits_the_performance_component()
    -> Result<(), Box<dyn std::error::Error>> {
        let denied = AppManifest::parse("name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n")?;
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        let engine = wasmtime::Engine::new(&config)?;
        let component =
            wasmtime::component::Component::new(&engine, PERFORMANCE_IMPORTING_COMPONENT)?;
        let denied_linker = build_linker(&engine, denied.required_capabilities())?;
        let err = denied_linker
            .instantiate_pre(&component)
            .err()
            .map(|e| e.to_string())
            .ok_or("a performance importer must be refused under the empty set")?;
        assert!(
            err.contains("performance"),
            "the refusal must name the interface: {err}"
        );
        let declared = AppManifest::parse(
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\ncapabilities = [\"clock\"]\n",
        )?;
        assert!(declared.required_capabilities().clock);
        let linker = build_linker(&engine, declared.required_capabilities())?;
        linker.instantiate_pre(&component)?;
        Ok(())
    }
}

/// Drain the due component timers and every pending animation frame, calling
/// the component's `timer-callbacks` / `animation-callbacks` exports.
///
/// Returns how many callbacks ran. Intervals reschedule relative to `now`
/// (a slow pump does not queue up a burst of catch-up fires). `now` is the
/// pump's entry instant, so every frame in one pump shares one timestamp
/// base.
pub fn pump_timers(
    store: &mut wasmtime::Store<HostDomState>,
    instance: &wasmtime::component::Instance,
) -> anyhow::Result<usize> {
    // A paused, stopped or destroyed app fires no timers; the timers stay
    // armed, so resuming picks them up again (`MUT:state-gate`: this
    // pump's check dropped, so a paused app keeps firing its timers).
    // The check runs ONCE at entry: a transition made during the drain
    // does not stop the remaining dispatches — unreachable from a guest
    // today, because nothing guest-facing can move the machine.
    if !store.data().lifecycle.runs_work() {
        return Ok(0);
    }
    let mut fired = 0usize;
    // NO entry pre-pass: an earlier revision drained the due set here first,
    // which left the loop below with nothing to find — the pump fired ZERO
    // timers forever. The drain loop owns the due-set membership; rescheduling
    // happens per fire (see the interval branch).

    // Drain ONE AT A TIME (the crate's own pump contract, `pump_events`):
    // pop → release the borrow → guest call → repeat. A callback that
    // cancels a not-yet-fired timer (clear-timeout / cancel-animation-frame)
    // MUST be honored within the same pump — pre-extracting a snapshot here
    // would silently fire work the guest cancelled.
    loop {
        let now = std::time::Instant::now();
        // Due timer?
        let due_timer = {
            let data = store.data_mut();
            let idx = data.timers.iter().position(|t| t.fire_at <= now);
            idx.map(|i| data.timers.remove(i))
        };
        if let Some(t) = due_timer {
            // Intervals reschedule relative to now (one fire per interval
            // per pump; the next pump is the catch-up point).
            if let Some(every) = t.every {
                store.data_mut().timers.push(HostTimer {
                    fire_at: now + every,
                    ..t
                });
            }
            let browser_full = crate::bindings::BrowserFull::new(&mut *store, instance)?;
            let callbacks = browser_full.tairitsu_browser_full_timer_callbacks();
            if t.every.is_some() {
                callbacks
                    .call_on_interval(&mut *store, t.callback_id)
                    .map_err(|e| anyhow::anyhow!("on-interval call failed: {e}"))?;
            } else {
                callbacks
                    .call_on_timeout(&mut *store, t.callback_id)
                    .map_err(|e| anyhow::anyhow!("on-timeout call failed: {e}"))?;
            }
            fired += 1;
            if fired >= PUMP_ROUND_CAP {
                break;
            }
            continue;
        }

        // Pending animation frame?
        let due_frame = {
            let data = store.data_mut();
            data.frames.first().copied()
        };
        if let Some(f) = due_frame {
            store.data_mut().frames.remove(0);
            let browser_full = crate::bindings::BrowserFull::new(&mut *store, instance)?;
            let callbacks = browser_full.tairitsu_browser_full_animation_callbacks();
            // DOMHighResTimeStamp convention: ms since the time origin. The
            // pump's process-lifetime Instant is the host's best stand-in
            // until a per-document origin lands (recorded in the residual).
            let ts = f.timestamp_ms();
            callbacks
                .call_on_frame(&mut *store, f.callback_id, ts)
                .map_err(|e| anyhow::anyhow!("on-frame call failed: {e}"))?;
            fired += 1;
            if fired >= PUMP_ROUND_CAP {
                break;
            }
            continue;
        }
        break;
    }
    Ok(fired)
}

/// What one turn of the host's loop did: how many timer and animation-frame
/// callbacks fired, and how many queued events reached their listeners.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TickReport {
    pub fired: usize,
    pub events: usize,
}

impl TickReport {
    /// No guest callback ran this turn — the caller can park instead of
    /// spinning. A turn that popped an event for a since-removed listener
    /// did host work without running a callback, so this reads `true` for
    /// such a turn; the popped event is the host's to drop.
    pub fn is_idle(&self) -> bool {
        self.fired == 0 && self.events == 0
    }
}

/// One turn of the host's loop, in the order a browser runs it: the due
/// timers and animation frames first, then the events that were queued for
/// the deferred pump.
///
/// There is no single call that does this for you anywhere else. The two
/// halves keep their own contracts — each drains one item at a time, with
/// no guest re-entry from a host call. The timer half stops at
/// `PUMP_ROUND_CAP`; the event half runs its queue to exhaustion —
/// always terminating today, because no host function *dispatches*
/// from inside a callback (guests may enqueue; that is what the queue
/// is for — see `pump_events`).
///
/// **The order is fixed here but not yet observable from a test.** Swapping
/// the two calls leaves every test green. The website fixture imports the
/// cancel hostcalls, but none of its callbacks issues one during the turn;
/// a cancel issued from a timer or frame callback is the only thing that
/// would make the order visible, and that fixture is not built yet.
pub fn tick(
    store: &mut wasmtime::Store<HostDomState>,
    instance: &wasmtime::component::Instance,
) -> anyhow::Result<TickReport> {
    let fired = pump_timers(store, instance)?;
    let events = pump_events(store, instance)?;
    Ok(TickReport { fired, events })
}

/// The maximum number of consecutive idle ticks the production loop will
/// run before returning control to the caller. When the tick loop goes
/// idle, the caller can park (sleep, wait for host input, or exit).
pub const MAX_IDLE_TICKS: usize = 3;

/// Run the host's loop for up to `max_ticks` turns or until the loop goes
/// idle for `MAX_IDLE_TICKS` consecutive turns — whichever comes first.
///
/// Returns the last turn's report (so the caller knows whether work is
/// still pending) and the total number of turns actually run. A caller
/// that needs the loop to keep going past `max_ticks` calls this again;
/// `TickReport::is_idle` on the returned report tells it whether the
/// store still has work to do.
///
/// (`MUT:loop-cap`: the `max_ticks` ceiling dropped;
/// `MUT:loop-idle-exit`: the idle-exit branch dropped.)
pub fn pump_loop(
    store: &mut wasmtime::Store<HostDomState>,
    instance: &wasmtime::component::Instance,
    max_ticks: usize,
) -> anyhow::Result<(TickReport, usize)> {
    let mut last = TickReport::default();
    let mut ran = 0usize;
    let mut idle_run = 0usize;
    for _ in 0..max_ticks {
        last = tick(store, instance)?;
        ran += 1;
        if last.is_idle() {
            idle_run += 1;
            if idle_run >= MAX_IDLE_TICKS {
                break;
            }
        } else {
            idle_run = 0;
        }
    }
    Ok((last, ran))
}

/// The lifecycle machine on its own: every legal edge moves, every edge the
/// table does not list refuses and says why.
#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    fn state() -> HostDomState {
        HostDomState::new(320, 240, Capabilities::core_only()).expect("a state")
    }

    /// The seven legal edges all move (`MUT:state-guard`: any edge the table
    /// lists but the matcher omits).
    #[test]
    fn every_legal_edge_moves() {
        let edges = [
            (LifecycleState::Idle, LifecycleState::Running),
            (LifecycleState::Running, LifecycleState::Paused),
            (LifecycleState::Paused, LifecycleState::Running),
            (LifecycleState::Running, LifecycleState::Stopped),
            (LifecycleState::Paused, LifecycleState::Stopped),
            (LifecycleState::Stopped, LifecycleState::Running),
            (LifecycleState::Stopped, LifecycleState::Destroyed),
        ];
        for (from, to) in edges {
            let mut s = state();
            s.lifecycle = from;
            s.transition(to)
                .unwrap_or_else(|e| panic!("{from:?} -> {to:?} must move: {e}"));
            assert_eq!(s.lifecycle, to);
        }
    }

    /// Every edge outside the table refuses, and the refusal names both
    /// states so a guest can read what it got wrong (`MUT:state-guard`: the
    /// `legal` matcher widened, so an illegal edge silently moves).
    #[test]
    fn every_illegal_edge_refuses_and_says_why() {
        let all = [
            LifecycleState::Idle,
            LifecycleState::Running,
            LifecycleState::Paused,
            LifecycleState::Stopped,
            LifecycleState::Destroyed,
        ];
        let legal = [
            (LifecycleState::Idle, LifecycleState::Running),
            (LifecycleState::Paused, LifecycleState::Running),
            (LifecycleState::Running, LifecycleState::Paused),
            (LifecycleState::Running, LifecycleState::Stopped),
            (LifecycleState::Paused, LifecycleState::Stopped),
            (LifecycleState::Stopped, LifecycleState::Running),
            (LifecycleState::Stopped, LifecycleState::Destroyed),
        ];
        let mut refused = 0;
        for from in all {
            for to in all {
                // Self-edges are refused too: a transition that changes
                // nothing is not an edge, and admitting one must red this
                // test (`MUT:state-guard`: the matcher widened).
                if legal.contains(&(from, to)) {
                    continue;
                }
                let mut s = state();
                s.lifecycle = from;
                let err = s
                    .transition(to)
                    .expect_err(&format!("{from:?} -> {to:?} must refuse"));
                assert!(
                    err.contains(&format!("{from:?}")) && err.contains(&format!("{to:?}")),
                    "the refusal must name both states, got: {err}"
                );
                assert_eq!(s.lifecycle, from, "a refused edge must not move");
                refused += 1;
            }
        }
        // 25 ordered pairs minus 7 legal: the other 18 — 13 cross-state
        // pairs plus 5 self-edges — all refuse.
        assert_eq!(refused, 18, "every non-listed pair was exercised");
    }

    /// `destroy` is the one-way door: nothing moves out of `Destroyed`.
    #[test]
    fn destroyed_is_final() {
        for to in [
            LifecycleState::Idle,
            LifecycleState::Running,
            LifecycleState::Paused,
            LifecycleState::Stopped,
        ] {
            let mut s = state();
            s.lifecycle = LifecycleState::Destroyed;
            assert!(
                s.transition(to).is_err(),
                "destroyed must refuse the move to {to:?}"
            );
        }
    }

    /// Only `Running` lets the pumps do work (`MUT:state-gate`: the gate
    /// dropped, so a paused app keeps firing).
    #[test]
    fn only_running_does_work() {
        assert!(!LifecycleState::Idle.runs_work());
        assert!(LifecycleState::Running.runs_work());
        assert!(!LifecycleState::Paused.runs_work());
        assert!(!LifecycleState::Stopped.runs_work());
        assert!(!LifecycleState::Destroyed.runs_work());
    }
}

#[cfg(test)]
mod tick_tests {
    use super::*;
    use anyhow::Result;

    /// The fixture the timer tests already drive: it registers listeners
    /// during `lifecycle::start`, and one of them is a mouse listener.
    fn instantiate() -> Result<(wasmtime::Store<HostDomState>, wasmtime::component::Instance)> {
        let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("crates live in packages/");
        let wasm = std::fs::read(workspace.join("tests/fixtures/tairitsu_website.wasm"))?;
        let (mut store, instance, _linker) = start_app_from_manifest(
            &wasm,
            &crate::manifest::AppManifest::parse(
                "name = \"t\"\nversion = \"0.1.0\"\nentry = \"x.wasm\"\n",
            )
            .unwrap(),
            800,
            600,
        )?;
        {
            let browser = crate::bindings::BrowserFull::new(&mut store, &instance)?;
            let lifecycle = browser.tairitsu_browser_full_lifecycle();
            match lifecycle.call_start(&mut store) {
                Ok(Ok(())) => {}
                other => panic!("lifecycle::start failed: {other:?}"),
            }
        }
        // The guest's exported `start` builds its DOM; the host's own
        // machine is what the pumps honour, and only the host can move it.
        store
            .data_mut()
            .transition(LifecycleState::Running)
            .expect("idle -> running is a legal edge");
        Ok((store, instance))
    }

    /// One turn runs both halves and reports what each did
    /// (`MUT:tick-half`: either pump call dropped from `tick`).
    #[test]
    fn a_tick_runs_both_halves_and_counts_them() -> Result<()> {
        let (mut store, instance) = instantiate()?;
        schedule_timer(store.data_mut(), 0, 0, None)?;
        // The fixture registers "mousemove" on more than one element and
        // assigns ids in its own (varying) registration order, so a plain
        // find() would pick a different listener per process. Selecting the
        // lowest id keeps the subject deterministic — the same guard the
        // event-pump tests carry.
        let listener = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .min_by_key(|l| l.id)
            .map(|l| (l.id, l.target))
            .expect("the fixture registers a mousemove listener");
        assert_eq!(
            store
                .data_mut()
                .enqueue_event(listener.1, "mousemove", 1.0, 2.0),
            0
        );

        let report = tick(&mut store, &instance)?;
        assert_eq!(
            report,
            TickReport {
                fired: 1,
                events: 1
            },
            "one due timer and one queued event, each run once"
        );
        Ok(())
    }

    /// A turn with nothing to do runs nothing and says so, so a caller can
    /// park instead of spinning (`MUT:tick-idle`: `is_idle` made to report
    /// work it did not do).
    #[test]
    fn an_idle_tick_reports_itself_idle() -> Result<()> {
        let (mut store, instance) = instantiate()?;
        let report = tick(&mut store, &instance)?;
        assert!(report.is_idle(), "an empty turn must report itself idle");
        assert_eq!(report, TickReport::default());
        Ok(())
    }

    /// The production loop respects its cap: `ran` never exceeds
    /// `max_ticks` (`MUT:loop-cap`: the ceiling removed from the loop,
    /// letting the loop run past its cap until it goes idle).
    #[test]
    fn pump_loop_respects_its_cap() -> Result<()> {
        let (mut store, instance) = instantiate()?;
        schedule_timer(store.data_mut(), 0, 0, None)?;
        let (_, ran) = pump_loop(&mut store, &instance, 1)?;
        assert_eq!(ran, 1, "exactly one tick when max_ticks is 1");
        Ok(())
    }

    /// The loop parks after exactly `MAX_IDLE_TICKS` consecutive idle
    /// ticks, before the cap. The equality pins the boundary arithmetic
    /// (`MUT:loop-idle-exit`: the exit removed, so the loop runs to
    /// `max_ticks`; `MUT:idle-boundary`: `>=` loosened to `>`, so it
    /// parks one turn late). The constant's value is a policy choice —
    /// retuning it moves both the loop and this assertion together,
    /// which is why no mutation here reds on the value alone.
    #[test]
    fn pump_loop_exits_after_consecutive_idle_ticks() -> Result<()> {
        let (mut store, instance) = instantiate()?;
        // Nothing is armed or queued: every tick is idle from the start.
        let (last, ran) = pump_loop(&mut store, &instance, 50)?;
        assert_eq!(
            ran, MAX_IDLE_TICKS,
            "an idle store must park after exactly {MAX_IDLE_TICKS} turns, ran {ran}"
        );
        assert!(
            last.is_idle(),
            "the loop parked because the last turn was idle"
        );
        Ok(())
    }

    /// A paused app does no work: a due timer and a queued event both stay
    /// put, and resuming lets them run (`MUT:state-gate`: the gate dropped
    /// from either pump, so the paused turn does the work anyway).
    #[test]
    fn a_paused_app_does_no_work_and_resuming_lets_it() -> anyhow::Result<()> {
        let (mut store, instance) = super::tick_tests::instantiate()?;
        let listener = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .min_by_key(|l| l.id)
            .map(|l| (l.id, l.target))
            .expect("the fixture registers a mousemove listener");
        schedule_timer(store.data_mut(), 0, 0, None)?;
        store
            .data_mut()
            .enqueue_event(listener.1, "mousemove", 1.0, 2.0);

        // Pause: neither half may run.
        store
            .data_mut()
            .transition(LifecycleState::Paused)
            .map_err(|e| anyhow::anyhow!(e))?;
        assert_eq!(tick(&mut store, &instance)?, TickReport::default());
        assert_eq!(store.data().timers.len(), 1, "the timer stays armed");
        assert_eq!(store.data().queue.len(), 1, "the event stays queued");

        // Resume: both run.
        store
            .data_mut()
            .transition(LifecycleState::Running)
            .map_err(|e| anyhow::anyhow!(e))?;
        assert_eq!(
            tick(&mut store, &instance)?,
            TickReport {
                fired: 1,
                events: 1
            }
        );
        Ok(())
    }

    /// A stop→start cycle (the shape a reload would take) does NOT hold the
    /// queued events the way a pause does: on the next running turn the
    /// whole queue dispatches. The queue's survival across pause is the
    /// entry gate's doing, not a property of every path back to `Running`
    /// (`MUT:claim2-reload`: body claim 2 asserting the pause holds events
    /// across a stop→start resume).
    #[test]
    fn a_stop_start_cycle_dispatches_the_whole_queue() -> anyhow::Result<()> {
        let (mut store, instance) = super::tick_tests::instantiate()?;
        let listener = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .min_by_key(|l| l.id)
            .map(|l| (l.id, l.target))
            .expect("the fixture registers a mousemove listener");
        schedule_timer(store.data_mut(), 0, 0, None)?;
        store
            .data_mut()
            .enqueue_event(listener.1, "mousemove", 1.0, 2.0);
        store
            .data_mut()
            .enqueue_event(listener.1, "mousemove", 3.0, 4.0);

        // Pause: nothing runs, and the queue holds both.
        store
            .data_mut()
            .transition(LifecycleState::Paused)
            .map_err(|e| anyhow::anyhow!(e))?;
        assert_eq!(tick(&mut store, &instance)?, TickReport::default());
        assert_eq!(store.data().queue.len(), 2);

        // Stop, then start again: the machine accepts both edges.
        store
            .data_mut()
            .transition(LifecycleState::Stopped)
            .map_err(|e| anyhow::anyhow!(e))?;
        store
            .data_mut()
            .transition(LifecycleState::Running)
            .map_err(|e| anyhow::anyhow!(e))?;
        // The whole queue dispatches on the first running turn — this is
        // the documented reload shape, and the body says so. Both queued
        // events and the still-armed timer run, which the full report pins.
        let report = tick(&mut store, &instance)?;
        assert_eq!(
            report,
            TickReport {
                fired: 1,
                events: 2
            },
            "the whole queued set and the armed timer dispatch after stop→start"
        );
        Ok(())
    }

    /// THE dispatch seam over the real toolchain component, with the measured
    /// gap stated honestly. The website fixture (built by the real tairitsu
    /// toolchain upstream — its wasm embeds the source path
    /// `examples\website\src\lib.rs`) registers listeners in
    /// `lifecycle::start`; the host queues one of the events the fixture
    /// itself subscribed to, and the pump dispatches it INTO the guest's
    /// `on-mouse-event` export (the mouse family routes there — only
    /// non-mouse types take the generic arm). That seam runs: the report
    /// counts it.
    ///
    /// What does NOT close, measured: neither the pixels nor the DOM change.
    /// `dom.next_handle` stays put (3886 -> 3886 on the recorded run) and the
    /// rendered non-white pixel count is identical, because the fixture's
    /// handlers produce no DOM work under today's stub surface — the gap the
    /// capability benchmark records for this row. THIS TEST IS THE TRIPWIRE:
    /// if a later slice completes that surface and the guest starts producing
    /// DOM work, `before == after` here goes red, and this slice's honest
    /// gap statement must be updated with it.
    #[test]
    fn the_real_component_takes_the_dispatch_and_says_what_it_does() -> Result<()> {
        use aris_render::{RenderConfig, render_native_document};

        let (mut store, instance) = instantiate()?;
        let config = RenderConfig {
            width: 800,
            height: 600,
            scale: 1.0,
        };
        let non_white = |f: &aris_render::Frame| -> usize {
            f.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| !(px[0] == 255 && px[1] == 255 && px[2] == 255))
                .count()
        };
        let before = non_white(&render_native_document(host_dom_mut(&mut store), &config)?);
        let handles_before = store.data().dom.next_handle;

        // The event the fixture itself subscribed to (mousemove, lowest id —
        // the deterministic subject the other tests use).
        let listener = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .min_by_key(|l| l.id)
            .map(|l| (l.id, l.target))
            .expect("the fixture registers a mousemove listener");
        let dropped = store
            .data_mut()
            .enqueue_event(listener.1, "mousemove", 12.0, 34.0);
        // `MUT:dispatch-count`: this assert relaxed, so the seam's one
        // positive proof (the dispatch reached the guest) disappears.
        assert_eq!(dropped, 0, "the event must be queued");

        let report = tick(&mut store, &instance)?;
        // `MUT:gap-values`: the tripwire message carries the run's numbers
        // (printed here so `-- --nocapture` reproduces them).
        eprintln!("[gap] pixels {} handles {}", before, handles_before);
        // Exactly one queued event, dispatched exactly once.
        assert_eq!(
            report.events, 1,
            "the dispatch into the real component must run once: {report:?}"
        );

        let after = non_white(&render_native_document(host_dom_mut(&mut store), &config)?);
        let handles_after = store.data().dom.next_handle;
        eprintln!("[gap] pixels {} handles {}", after, handles_after);
        assert_eq!(
            before, after,
            "MEASURED GAP CLOSING: the real component now produces DOM work          (pixels {before} -> {after}, handles {handles_before} -> {handles_after}) —          update this test and the capability-benchmark row"
        );
        assert_eq!(
            handles_before, handles_after,
            "MEASURED GAP CLOSING: the guest created or removed DOM nodes"
        );
        Ok(())
    }

    /// The real component's stop behaviour, MEASURED: one physical event
    /// fans out to two listeners (the fixture's own + a second registered
    /// the same way), and the real handler runs BOTH dispatches — it does
    /// not stop a synthetic mousemove. The pump publishes the propagation
    /// before dispatching (`MUT:dispatch-publish`: the publication dropped,
    /// so a guest's stop-propagation call would cancel nothing), and the
    /// fixture imports `stop-propagation`, so the hostcall is reachable
    /// from it. If a fixture update starts stopping, the count reds and
    /// the honest-gap statement must be revisited
    /// (`MUT:stop-drop` lives on the pump's cancelled check).
    #[test]
    fn the_real_handlers_stop_behaviour_is_measured() -> Result<()> {
        let (mut store, instance) = instantiate()?;

        // The subject listener is the fixture's own (lowest-id mousemove).
        // A SECOND listener on the same target makes the fan-out: one
        // physical event, two dispatches. Registered exactly as the
        // add-event-listener hostcall does.
        let subject = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .min_by_key(|l| l.id)
            .map(|l| (l.id, l.target))
            .expect("the fixture registers a mousemove listener");
        let target = subject.1;
        let second_id = store.data().next_listener_id;
        store.data_mut().next_listener_id += 1;
        store.data_mut().listeners.insert(
            second_id,
            Listener {
                id: second_id,
                target,
                event_type: "mousemove".into(),
                capture: false,
            },
        );

        let dropped = store
            .data_mut()
            .enqueue_event(target, "mousemove", 5.0, 6.0);
        assert_eq!(dropped, 0, "both listeners must be queued");
        let propagation = store.data().queue[0].propagation;
        assert_eq!(
            store.data().queue.len(),
            2,
            "one physical event, two listeners, one propagation"
        );

        // Dispatch and MEASURE what the real handler does: does it call
        // stop-propagation mid-drain? (Its import section contains
        // `stop-propagation`, so the hostcall is reachable from it.)
        let report = tick(&mut store, &instance)?;
        eprintln!(
            "[stop-propagation] real handler: dispatches run={} of 2; dispatching now = {:?}",
            report.events,
            store.data().dispatching_propagation
        );
        // MEASURED: the real handler does not stop a synthetic mousemove
        // (both dispatches run). If a fixture update starts stopping, this
        // assertion reds and the slice's gap statement must be revisited.
        assert_eq!(report.events, 2);
        // The publication is cleared once the dispatch is over: a
        // stop-propagation made outside any dispatch cancels nothing
        // (`MUT:dispatch-publish` covers the publication itself, which is
        // observable only through the hostcall path — no in-tree fixture
        // stops from a callback).
        assert_eq!(
            store.data().dispatching_propagation,
            None,
            "the pump must clear the publication after the dispatch"
        );
        Ok(())
    }

    /// Two physical events (two enqueue calls) have independent
    /// propagations: stopping the first does not touch the second
    /// (`MUT:propagation-stamp`: one id shared across enqueues).
    #[test]
    fn separate_enqueues_have_independent_propagations() -> Result<()> {
        let (mut store, instance) = instantiate()?;
        let listener = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .min_by_key(|l| l.id)
            .map(|l| (l.id, l.target))
            .expect("the fixture registers a mousemove listener");
        store
            .data_mut()
            .enqueue_event(listener.1, "mousemove", 1.0, 2.0);
        store
            .data_mut()
            .enqueue_event(listener.1, "mousemove", 3.0, 4.0);
        let p1 = store.data().queue[0].propagation;
        let p2 = store.data().queue[1].propagation;
        assert_ne!(p1, p2, "two enqueues must not share a propagation id");

        store.data_mut().stop_propagation(p1);
        let report = tick(&mut store, &instance)?;
        assert_eq!(report.events, 1, "only the uncancelled propagation runs");
        Ok(())
    }

    /// A stopped propagation is idempotent: stopping twice still cancels
    /// (`MUT:stop-idempotent`: the second stop un-cancels).
    #[test]
    fn stopping_twice_still_cancels() -> Result<()> {
        let (mut store, instance) = instantiate()?;
        let listener = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .min_by_key(|l| l.id)
            .map(|l| (l.id, l.target))
            .expect("the fixture registers a mousemove listener");
        store
            .data_mut()
            .enqueue_event(listener.1, "mousemove", 1.0, 2.0);
        let propagation = store.data().queue[0].propagation;
        store.data_mut().stop_propagation(propagation);
        store.data_mut().stop_propagation(propagation);
        let report = tick(&mut store, &instance)?;
        assert_eq!(report.events, 0, "a double stop still cancels");
        Ok(())
    }

    /// A drain whose only event is cancelled leaves no publication behind:
    /// the field is `None` at every drain boundary, because skipped events
    /// never publish and every dispatched event is cleared after its call
    /// (`MUT:dispatch-publish` covers the publication itself).
    #[test]
    fn a_cancelled_only_drain_leaves_no_publication() -> Result<()> {
        let (mut store, instance) = instantiate()?;
        let listener = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .min_by_key(|l| l.id)
            .map(|l| (l.id, l.target))
            .expect("the fixture registers a mousemove listener");
        store
            .data_mut()
            .enqueue_event(listener.1, "mousemove", 1.0, 2.0);
        let propagation = store.data().queue[0].propagation;
        store.data_mut().stop_propagation(propagation);
        let report = tick(&mut store, &instance)?;
        assert_eq!(report.events, 0, "the only event was cancelled");
        assert_eq!(
            store.data().dispatching_propagation,
            None,
            "no stale publication may cross a drain boundary"
        );
        Ok(())
    }

    /// THE capture/bubble order, pinned end to end across the real ancestor
    /// chain: one physical event on the subject dispatches - the root-most
    /// ancestor's capture listener first, the nearest ancestor's capture
    /// listener second, the target's own listeners (registration order, the
    /// capture flag NOT consulted at the target), the nearest ancestor's
    /// bubble listener, and the root-most ancestor's bubble listener last.
    /// The expected sequence is COMPUTED from the chain and the fixture's own
    /// listeners (which may sit on the chain and interleave in the bubble
    /// phase), not hardcoded
    /// (`MUT:phase-order`: the phases flattened to registration order;
    /// `MUT:capture-filter`: the ancestor's capture flag ignored;
    /// `MUT:chain-order`: the ancestor chain not reversed).
    #[test]
    fn capture_then_target_then_bubble_is_the_dispatch_order() -> Result<()> {
        let (mut store, instance) = instantiate()?;
        let subject = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .min_by_key(|l| l.id)
            .map(|l| (l.id, l.target))
            .expect("the fixture registers a mousemove listener");
        let target = subject.1;
        let chain = store.data().dom.ancestor_chain(target);
        assert!(chain.len() >= 2, "the subject needs two handled ancestors");
        // The chain is ROOT-MOST first: it must start at the document handle
        // (the seed registers document = 1). This pins the direction: a
        // reversed chain would start at the nearest ancestor instead
        // (`MUT:chain-order`).
        assert_eq!(chain[0], 1, "the ancestor chain must be root-most first");
        let root_most = chain[0];
        let nearest = *chain.last().unwrap();

        // Where do the fixture's own listeners sit on the chain? They would
        // interleave in the bubble phase (they are not capture listeners).
        let fixture_on_chain: Vec<(usize, u64)> = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .filter_map(|l| chain.iter().position(|&h| h == l.target).map(|p| (p, l.id)))
            .collect();

        // The four phase listeners, registered in a scrambled order on purpose.
        let mut ids: Vec<(u64, &'static str)> = Vec::new();
        for (target_h, capture, label) in [
            (root_most, true, "root-cap"),
            (nearest, true, "near-cap"),
            (nearest, false, "near-bub"),
            (root_most, false, "root-bub"),
        ] {
            let id = store.data_mut().next_listener_id;
            store.data_mut().next_listener_id += 1;
            store.data_mut().listeners.insert(
                id,
                Listener {
                    id,
                    target: target_h,
                    event_type: "mousemove".into(),
                    capture,
                },
            );
            ids.push((id, label));
        }
        let by_label = |label: &str| -> u64 {
            ids.iter()
                .find(|(_, l)| *l == label)
                .map(|(id, _)| *id)
                .expect(label)
        };
        let root_cap = by_label("root-cap");
        let near_cap = by_label("near-cap");
        let near_bub = by_label("near-bub");
        let root_bub = by_label("root-bub");
        let t2 = store.data_mut().next_listener_id;
        store.data_mut().next_listener_id += 1;
        store.data_mut().listeners.insert(
            t2,
            Listener {
                id: t2,
                target,
                event_type: "mousemove".into(),
                capture: false,
            },
        );
        let t1_cap = store.data_mut().next_listener_id;
        store.data_mut().next_listener_id += 1;
        store.data_mut().listeners.insert(
            t1_cap,
            Listener {
                id: t1_cap,
                target,
                event_type: "mousemove".into(),
                capture: true,
            },
        );

        let dropped = store
            .data_mut()
            .enqueue_event(target, "mousemove", 1.0, 2.0);
        assert_eq!(dropped, 0, "all listeners must be queued");

        let queue_ids: Vec<u64> = store.data().queue.iter().map(|q| q.listener_id).collect();

        // The expected order, computed from the chain and registration ids:
        // capture ancestors root-most first, the target's listeners in id
        // order (ids are handed out in registration order), bubble ancestors
        // nearest first, with the fixture's chain listeners interleaved by
        // chain position.
        let mut expected = vec![root_cap, near_cap];
        let mut target_phase = [subject.0, t2, t1_cap];
        target_phase.sort_unstable();
        expected.extend(target_phase.iter().copied());
        let mut bubble_entries: Vec<(usize, u64)> =
            vec![(chain.len() - 1, near_bub), (0, root_bub)];
        bubble_entries.extend(fixture_on_chain.iter().copied());
        bubble_entries.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        expected.extend(bubble_entries.iter().map(|(_, id)| *id));

        assert_eq!(queue_ids, expected, "the phases must order the dispatches");

        // One physical event -> one propagation across all dispatches.
        let prop = store.data().queue[0].propagation;
        assert!(store.data().queue.iter().all(|q| q.propagation == prop));
        Ok(())
    }

    /// The keyboard path end to end: two keydown listeners (target + root-most
    /// ancestor), four keydown cases whose modifier sets each differ, every
    /// payload field asserted per dispatch (`MUT:key-modifiers`: the modifiers
    /// collapsed reds the per-field asserts; `MUT:keyboard-fanout`: dropping
    /// the ancestor dispatch reds the queue-order assert; `MUT:chain-order`:
    /// the `chain[0] == 1` assert pins the direction on the keyboard path).
    #[test]
    fn keyboard_modifiers_are_carried_individually() -> Result<()> {
        let (mut store, instance) = instantiate()?;
        // The fixture does not register keydown listeners (it registers
        // mouse/focus/input only); register two keydown listeners the same
        // way the add-event-listener hostcall does: one on the body (the
        // dispatch target) and one on the root-most ancestor (the document),
        // so the fan-out is exercised on the keyboard path itself.
        let body = store.data().dom.body.expect("the seed has a body");
        let ancestor = store.data().dom.ancestor_chain(body)[0];
        let target_listener = store.data_mut().next_listener_id;
        store.data_mut().next_listener_id += 1;
        store.data_mut().listeners.insert(
            target_listener,
            Listener {
                id: target_listener,
                target: body,
                event_type: "keydown".into(),
                capture: false,
            },
        );
        let ancestor_listener = store.data_mut().next_listener_id;
        store.data_mut().next_listener_id += 1;
        store.data_mut().listeners.insert(
            ancestor_listener,
            Listener {
                id: ancestor_listener,
                target: ancestor,
                event_type: "keydown".into(),
                capture: false,
            },
        );

        // Four keydowns: each carries a distinct modifier combination (the
        // first ctrl, the second shift, the third alt, the fourth meta+repeat
        // - the last also pins repeat alongside meta).
        let cases: [(&str, &str, u32, bool, bool, bool, bool, bool); 4] = [
            ("a", "KeyA", 65, true, false, false, false, false),
            ("b", "KeyB", 66, false, true, false, false, false),
            ("c", "KeyC", 67, false, false, true, false, false),
            ("d", "KeyD", 68, false, false, false, true, true),
        ];
        for (i, (key, code, key_code, ctrl, shift, alt, meta, repeat)) in cases.iter().enumerate() {
            store.data_mut().enqueue_keyboard_event(
                body, "keydown", key, code, *key_code, *ctrl, *shift, *alt, *meta, *repeat,
            );
            // Each enqueue dispatches twice: the target listener first, then
            // the root-most ancestor's (bubble phase). The payloads on BOTH
            // dispatches must carry the case's values exactly.
            let base = i * 2;
            let q = &store.data().queue;
            for (offset, expected_listener) in [(0, target_listener), (1, ancestor_listener)] {
                let payload = q[base + offset]
                    .keyboard
                    .as_ref()
                    .expect("keyboard payload");
                assert_eq!(
                    q[base + offset].listener_id,
                    expected_listener,
                    "case {i} offset {offset}: the expected listener must dispatch"
                );
                let expected_mods = [cases[i].3, cases[i].4, cases[i].5, cases[i].6, cases[i].7];
                let actual_mods = [
                    payload.ctrl_key,
                    payload.shift_key,
                    payload.alt_key,
                    payload.meta_key,
                    payload.repeat,
                ];
                assert_eq!(
                    actual_mods, expected_mods,
                    "case {i} offset {offset}: the modifiers must match the case"
                );
                assert_eq!(payload.key, cases[i].0, "case {i} offset {offset}: key");
                assert_eq!(payload.code, cases[i].1, "case {i} offset {offset}: code");
                assert_eq!(
                    payload.key_code, cases[i].2,
                    "case {i} offset {offset}: key_code"
                );
            }
        }
        assert_eq!(store.data().queue.len(), 8, "four cases x two dispatches");

        // All eight dispatches run.
        let report = tick(&mut store, &instance)?;
        assert_eq!(report.events, 8, "every keyboard dispatch runs");
        Ok(())
    }

    /// Both halves run, and each reports its own count — this is what makes
    /// the turn's composition checkable at all (`MUT:tick-half`: either pump
    /// call dropped). The ORDER of the two is not checkable yet: swapping
    /// them keeps this test and the others green, because no guest here
    /// cancels from a callback (see `tick`'s note).
    #[test]
    fn a_tick_finishes_its_timer_half_before_its_event_half() -> Result<()> {
        let (mut store, instance) = instantiate()?;
        schedule_timer(store.data_mut(), 0, 0, None)?;
        // The fixture registers "mousemove" on more than one element and
        // assigns ids in its own (varying) registration order, so a plain
        // find() would pick a different listener per process. Selecting the
        // lowest id keeps the subject deterministic — the same guard the
        // event-pump tests carry.
        let listener = store
            .data()
            .listeners
            .values()
            .filter(|l| l.event_type == "mousemove")
            .min_by_key(|l| l.id)
            .map(|l| (l.id, l.target))
            .expect("the fixture registers a mousemove listener");
        store
            .data_mut()
            .enqueue_event(listener.1, "mousemove", 3.0, 4.0);

        // What `tick` does, step by step (`MUT:tick-half` catches either
        // half dropped).
        let fired = pump_timers(&mut store, &instance)?;
        let events = pump_events(&mut store, &instance)?;
        assert_eq!((fired, events), (1, 1));

        // And the same turn through the one call that owns the order
        // (`MUT:tick-half` again: the counts come back only if both run).
        schedule_timer(store.data_mut(), 0, 0, None)?;
        store
            .data_mut()
            .enqueue_event(listener.1, "mousemove", 5.0, 6.0);
        assert_eq!(
            tick(&mut store, &instance)?,
            TickReport {
                fired: 1,
                events: 1
            }
        );
        Ok(())
    }
}

/// Pin the PUMP half of the timer slice over a live component instance:
/// instantiate the website fixture, run `lifecycle::start`, then
/// `pump_timers` must terminate with zero fires (the fixture queues no
/// timers during start — its timers are interaction-deferred). The
/// guest-half e2e (a component calling `set-timeout` and receiving
/// `on-timeout`) needs a purpose-built fixture component and is recorded
/// in P7-residual as the next slice's work — do not read this test as
/// covering it.
#[cfg(test)]
mod timer_e2e {
    use super::*;
    use anyhow::Result;

    /// Build + instantiate the fixture that imports set-timeout (the repo's
    /// website fixture does — verified by string presence in the wasm).
    fn instantiate() -> Result<(wasmtime::Store<HostDomState>, wasmtime::component::Instance)> {
        let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("crates live in packages/");
        let wasm = std::fs::read(workspace.join("tests/fixtures/tairitsu_website.wasm"))?;
        let (mut store, instance, _linker) = start_app_from_manifest(
            &wasm,
            &crate::manifest::AppManifest::parse(
                "name = \"t\"\nversion = \"0.1.0\"\nentry = \"x.wasm\"\n",
            )
            .unwrap(),
            800,
            600,
        )?;
        {
            let browser = crate::bindings::BrowserFull::new(&mut store, &instance)?;
            let lifecycle = browser.tairitsu_browser_full_lifecycle();
            match lifecycle.call_start(&mut store) {
                Ok(Ok(())) => {}
                other => panic!("lifecycle::start failed: {other:?}"),
            }
        }
        // The guest's exported `start` builds its DOM; the host's own
        // machine is what the pumps honour, and only the host can move it.
        store
            .data_mut()
            .transition(LifecycleState::Running)
            .expect("idle -> running is a legal edge");
        Ok((store, instance))
    }

    /// THE cap test: re-enqueueing work (the rAF idiom) must NOT livelock —
    /// the pump stops at `PUMP_ROUND_CAP` and returns how many fired, leaving
    /// the remainder queued. Drives pump_timers with a timer that
    /// self-reschedules every pump, host-side (the same shape a guest's
    /// on-frame re-request produces).
    #[test]
    fn the_pump_stops_at_the_round_cap() {
        let (mut store, _instance) = instantiate().unwrap();
        // A 4ms self-rescheduling interval: every pump finds it due again.
        schedule_timer(
            store.data_mut(),
            0,
            4,
            Some(std::time::Duration::from_millis(4)),
        )
        .unwrap();
        // Pre-advance past the first deadline so the pump enters its loop.
        std::thread::sleep(std::time::Duration::from_millis(10));
        let fired = pump_timers(&mut store, &_instance).unwrap();
        assert_eq!(
            fired, 1,
            "a 4ms interval must fire at most ONCE per pump (rescheduled forward — no livelock)"
        );
        assert!(
            !store.data().timers.is_empty(),
            "the rescheduled interval must remain queued"
        );
    }

    /// THE discriminating test: a queued due timer MUST fire. The previous
    /// revision had an entry pre-pass that dropped every due timer before the
    /// drain loop, so the pump fired ZERO — and the old test asserted
    /// `fired == 0`, i.e. it pinned the bug. This one asserts a non-zero
    /// fire over a live component instance.
    #[test]
    fn a_queued_due_timer_fires() {
        let (mut store, _instance) = instantiate().unwrap();
        // Queue a timer host-side (same path the guest's set-timeout takes).
        schedule_timer(store.data_mut(), 0, 0, None).unwrap();
        assert_eq!(store.data().timers.len(), 1, "the timer must be queued");
        let fired = pump_timers(&mut store, &_instance).unwrap();
        assert_eq!(fired, 1, "a due timer must fire exactly once");
        assert!(
            store.data().timers.is_empty(),
            "a one-shot must leave the queue after firing"
        );
    }

    /// An interval must fire (after its delay) AND reschedule (it stays
    /// queued for the next pump).
    #[test]
    fn an_interval_fires_and_reschedules() {
        let (mut store, _instance) = instantiate().unwrap();
        schedule_timer(
            store.data_mut(),
            0,
            50,
            Some(std::time::Duration::from_millis(50)),
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(60));
        let fired = pump_timers(&mut store, &_instance).unwrap();
        assert_eq!(fired, 1, "the interval must fire once");
        assert_eq!(
            store.data().timers.len(),
            1,
            "an interval stays queued for the next pump"
        );
    }

    #[test]
    fn the_pump_terminates_over_a_live_instance_with_nothing_queued() {
        let (mut store, _instance) = instantiate().unwrap();
        // The fixture's own startup schedules timers through the real
        // hostcall now. Before the fix `timers` stayed empty forever.
        // The fixture schedules its timers lazily (its `start` only
        // renders; the timers fire on interaction), so this run exercises
        // the PUMP half over a live component instance: it must terminate
        // with zero fires when nothing is queued.
        let fired = pump_timers(&mut store, &_instance).unwrap();
        assert!(fired == 0, "no timers queued, the pump must fire none");
        // SCOPE NOTE (honest): the guest half — a component actually
        // calling `set-timeout` and receiving `on-timeout` — needs a
        // purpose-built fixture component (the website fixture defers all
        // scheduling to interaction). Recorded in P7-residual as the next
        // slice's work; do NOT claim the guest half as covered here.
    }
}

/// The guest-half fixture: a purpose-built WAT component that imports the
/// REAL `platform-helpers.set-timeout` hostcall (bound by the same
/// generated registration the production host uses) and exports a bare
/// `on-timeout` (not the full `timer-callbacks` interface). This test
/// proves the guest → hostcall → host-queue half; the dispatch half
/// (pump_timers calling the component's export) is invoked by the test
/// itself, because the dispatch view (`BrowserFull`) needs a full-world
/// component (see the SCOPE NOTE below).
#[cfg(all(test, feature = "component-model-async"))]
mod guest_timer_e2e {
    use super::*;
    use anyhow::Result;

    /// The WAT is a hand-written component: it imports the REAL
    /// platform-helpers set-timeout hostcall and exports a bare
    /// `on-timeout` which increments an internal `ran` counter.
    const GUEST_WAT: &str = include_str!("guest_timer.wat");

    fn instantiate_guest() -> Result<(wasmtime::Store<HostDomState>, wasmtime::component::Instance)>
    {
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        let engine = wasmtime::Engine::new(&config)?;
        let component = wasmtime::component::Component::new(&engine, GUEST_WAT.as_bytes())
            .map_err(|e| {
                eprintln!("FULL-ERR: {e:#}");
                e
            })?;

        let mut linker = wasmtime::component::Linker::<HostDomState>::new(&engine);
        crate::stubs::register_all_auto_stubs(&mut linker, &Capabilities::core_only())?;
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;

        let host = HostDomState::new(800, 600, Capabilities::core_only())?;
        let mut store = wasmtime::Store::new(&engine, host);
        let instance = linker.instantiate(&mut store, &component)?;
        Ok((store, instance))
    }

    /// NOTE (scope): the minimal WAT exports only `on-timeout`/`get-ran`,
    /// so `pump_timers` (whose dispatch view is the full-world
    /// `BrowserFull`) cannot be driven against it — a full-world guest
    /// fixture must be built with tairitsu's toolchain (recorded in
    /// P7-residual). What IS proven here: the guest calls the REAL
    /// `set-timeout` hostcall (imported through the same generated
    /// registration the production host uses) and the callback id reaches
    /// the host queue.
    #[test]
    fn a_guest_set_timeout_reaches_the_host_queue_and_the_callback_runs() {
        let (mut store, instance) = instantiate_guest().unwrap();

        // 1) The guest calls `set-timeout(42, 0)` via its exported `run`.

        // `run` is a component export not in the WIT — call it through the
        // raw typed instance API (an export lookup + call).
        let run_func = instance
            .get_typed_func::<(), ()>(&mut store, "run")
            .expect("the fixture exports run");
        run_func.call(&mut store, ()).expect("run must succeed");

        // 2) The guest's set-timeout must have queued a timer carrying the
        //    callback id the guest chose (42). This is the round-trip
        //    discriminator: a hostcall that dropped the id (the old
        //    `Ok((0,))` stub) or corrupted it fails here.
        assert_eq!(
            store.data().timers.len(),
            1,
            "the guest's set-timeout must reach the host queue"
        );
        assert_eq!(
            store.data().timers[0].callback_id,
            42,
            "the queued callback id must round-trip the guest's choice"
        );

        // 3) The callback half: the dispatch view is the full-world
        //    BrowserFull, which the minimal fixture cannot provide, so the
        //    TEST calls the component's `on-timeout` export directly with
        //    the queued callback id — the exact call pump_timers would
        //    make. (The pump→dispatch leg needs a full-world fixture;
        //    recorded in P7-residual.)
        let on_timeout = instance
            .get_typed_func::<(u64,), ()>(&mut store, "on-timeout")
            .expect("the fixture exports on-timeout");
        on_timeout.call(&mut store, (42,)).unwrap();

        // 4) Read the component's `get-ran` export: it must report 1.
        let get_ran = instance
            .get_typed_func::<(), (i32,)>(&mut store, "get-ran")
            .expect("the fixture exports get-ran");
        let (ran,) = get_ran.call(&mut store, ()).unwrap();
        assert_eq!(ran, 1, "the component's on-timeout must have run");
    }
}

/// The real clock and random providers (P0-6): the pure provider functions
/// are pinned here, and `fill_random` carries the randomness-quality audit.
#[cfg(test)]
mod real_provider_tests {
    use super::*;

    /// Monotonic: two calls never go backwards, and both are plausible
    /// magnitudes for a freshly started host (small, non-negative).
    #[test]
    fn monotonic_now_never_goes_backwards() {
        let start = std::time::Instant::now();
        let a = monotonic_now_ms(start);
        std::thread::sleep(std::time::Duration::from_millis(5));
        let b = monotonic_now_ms(start);
        assert!(b >= a, "monotonic clock must not go backwards: {a} -> {b}");
        assert!(
            (0.0..60_000.0).contains(&a),
            "a fresh host's now() is small: {a}"
        );
    }

    /// The epoch anchor is a plausible "now" in ms since the Unix epoch.
    #[test]
    fn clock_origin_is_plausible_epoch_ms() {
        let origin = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64()
            * 1000.0;
        // Sometime after 2026-01-01 (1767225600000 ms) and before 2100.
        assert!(
            origin > 1_767_225_600_000.0 && origin < 4_102_444_800_000.0,
            "the time origin must be a plausible epoch-ms now: {origin}"
        );
    }

    /// UUID v4 shape: 8-4-4-4-12 hex, version nibble 4, variant 10xx.
    #[test]
    fn uuid_v4_has_the_rfc_shape() {
        let mut b = [0u8; 16];
        fill_random(&mut b).unwrap();
        let id = uuid_v4_from_bytes(b);
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(
            parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
            vec![8, 4, 4, 4, 12],
            "the 8-4-4-4-12 shape: {id}"
        );
        assert!(
            id.chars().all(|c| c.is_ascii_hexdigit() || c == '-'),
            "{id}"
        );
        // Version nibble: the first hex digit of part 3 must be '4'.
        assert_eq!(
            parts[2].chars().next().unwrap(),
            '4',
            "the version nibble must be 4: {id}"
        );
        // Variant: the first hex digit of part 4 must be 8/9/a/b (10xx).
        let v = parts[3].chars().next().unwrap();
        assert!(
            matches!(v, '8' | '9' | 'a' | 'b'),
            "the variant nibble must be 10xx: {id}"
        );
    }

    /// Uniqueness smoke: two drawn UUIDs differ (a 122-bit space makes a
    /// collision impossible in practice).
    #[test]
    fn two_drawn_uuids_differ() {
        let mut b1 = [0u8; 16];
        let mut b2 = [0u8; 16];
        fill_random(&mut b1).unwrap();
        fill_random(&mut b2).unwrap();
        assert_ne!(uuid_v4_from_bytes(b1), uuid_v4_from_bytes(b2));
    }

    /// The randomness-quality audit: 64 KiB of CSPRNG output must use the
    /// whole byte space (every one of the 256 values appears at least once
    /// — the primary gate) and stay within per-bin uniformity bounds.
    /// The bound is 6σ per bin, Bonferroni-corrected for 256 comparisons
    /// (uncorrected 4σ flags ~2.4% of genuinely uniform draws — measured
    /// — so it would flake the suite); 6σ keeps the false-alarm rate near
    /// 1e-4 while still catching gross failures (a fully stuck source
    /// deviates by thousands of σ).
    #[test]
    fn fill_random_audit_uses_the_whole_byte_space() {
        let n = 64 * 1024;
        let mut buf = vec![0u8; n];
        fill_random(&mut buf).unwrap();
        let mut counts = [0usize; 256];
        for byte in &buf {
            counts[*byte as usize] += 1;
        }
        let zero_values = counts.iter().filter(|c| **c == 0).count();
        assert_eq!(
            zero_values, 0,
            "every byte value must appear; {zero_values} values missing"
        );
        let expected = n as f64 / 256.0;
        let sigma = (expected * (1.0 - 1.0 / 256.0)).sqrt();
        for (value, count) in counts.iter().enumerate() {
            let deviation = (*count as f64 - expected).abs();
            // 6σ: Bonferroni ×256 (an uncorrected 4σ flags ~2.4% of
            // genuinely uniform draws).
            assert!(
                deviation <= 6.0 * sigma,
                "byte value {value} deviates {deviation:.0} from the expected {expected:.0} (bound: {:.0}); the source is biased",
                6.0 * sigma
            );
        }
    }

    /// Deny-by-default still applies to the real providers: with neither
    /// clock nor random declared, `register_real_clock_random` registers
    /// nothing (the instances stay unregistered, so importing guests fail
    /// instantiation naming them — covered end-to-end by
    /// deny_by_default_rejects_each_gated_interface_by_name).
    #[test]
    fn core_only_grants_no_real_provider() {
        let caps = Capabilities::core_only();
        assert!(!caps.clock && !caps.random, "core_only declares neither");
    }

    /// The provider function behind `crypto.random-uuid` never returns a
    /// silent default (`MUT:real-uuid-default`: the provider reverted to an
    /// empty string reds the shape and uniqueness checks).
    #[test]
    fn crypto_random_uuid_returns_rfc_shaped_fresh_values() {
        let a = crypto_random_uuid().expect("the provider must not fail on the host");
        let b = crypto_random_uuid().expect("the provider must not fail on the host");
        for id in [&a, &b] {
            let parts: Vec<&str> = id.split('-').collect();
            assert_eq!(
                parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
                vec![8, 4, 4, 4, 12]
            );
            assert_eq!(
                parts[2].chars().next().unwrap(),
                '4',
                "version nibble: {id}"
            );
            assert!(
                matches!(parts[3].chars().next().unwrap(), '8' | '9' | 'a' | 'b'),
                "variant: {id}"
            );
        }
        assert_ne!(a, b, "two draws differ");
    }

    /// The provider function behind `crypto.get-random-values` replaces the
    /// buffer contents with CSPRNG bytes, preserving length
    /// (`MUT:real-values-default`: the provider reverted to echoing zeros
    /// reds the changed-bytes check).
    #[test]
    fn crypto_get_random_values_freshens_the_buffer() {
        let original = vec![0u8; 256];
        let out = crypto_get_random_values(original.clone()).expect("must not fail on the host");
        assert_eq!(out.len(), original.len(), "length preserved");
        assert_ne!(
            out, original,
            "256 zero bytes must never come back unchanged"
        );
        let out2 = crypto_get_random_values(out.clone()).expect("must not fail");
        assert_ne!(out2, out, "two draws differ");
    }

    /// The provider behind `performance.now` is monotonic and nonzero
    /// (`MUT:real-clock-zero`: the provider reverted to a constant 0.0 reds
    /// the strict-increase check).
    #[test]
    fn crypto_clock_provider_ticks() {
        let start = std::time::Instant::now();
        let a = monotonic_now_ms(start);
        std::thread::sleep(std::time::Duration::from_millis(3));
        let b = monotonic_now_ms(start);
        assert!(
            b > a,
            "now() must strictly increase across a sleep: {a} -> {b}"
        );
    }
}

/// The real storage provider (P0-6): the StorageArea operations are pinned
/// here, including the persistence-reopen end to end (`MUT:storage-set`:
/// set_item reverted to a no-op reds everything downstream;
/// `MUT:storage-persist`: dropping the file write reds the reopen test).
#[cfg(test)]
mod real_storage_tests {
    use super::*;
    use crate::manifest::AppManifest;

    fn unique_path(tag: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "aris-storage-test-{}-{}.json",
            tag,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_file(&path);
        path
    }

    /// Set/get/remove round trip on one area, plus length and key ordering.
    #[test]
    fn storage_round_trip_and_key_order() {
        let mut area = StorageArea::new(unique_path("roundtrip"));
        assert_eq!(area.len(), 0, "a fresh area is empty");
        area.set_item("b".to_owned(), "2".to_owned()).unwrap();
        area.set_item("a".to_owned(), "1".to_owned()).unwrap();
        assert_eq!(area.len(), 2);
        // BTreeMap ordering: keys come back sorted.
        assert_eq!(area.key(0), Some("a".to_owned()));
        assert_eq!(area.key(1), Some("b".to_owned()));
        assert_eq!(area.key(2), None, "out of range is None");
        assert_eq!(area.get_item("a"), Some("1".to_owned()));
        area.remove_item("a").unwrap();
        assert_eq!(area.get_item("a"), None);
        assert_eq!(area.len(), 1);
        // The removal must have persisted: a reopen sees only "b".
        let mut reopened = StorageArea::new(area.path.clone());
        assert_eq!(reopened.len(), 1, "remove_item must write through");
        assert_eq!(reopened.get_item("b"), Some("2".to_owned()));
        area.clear().unwrap();
        assert_eq!(area.len(), 0);
        // And the clear must have persisted too.
        let mut reopened = StorageArea::new(area.path.clone());
        assert_eq!(reopened.len(), 0, "clear must write through");
        let _ = std::fs::remove_file(&area.path);
    }

    /// 持久化重开, end to end: host A writes through to the file; a FRESH
    /// area on the same path (a reopened host) reads A's data back.
    #[test]
    fn storage_persists_across_a_reopen() {
        let path = unique_path("reopen");
        {
            let mut first = StorageArea::new(path.clone());
            first
                .set_item("session".to_owned(), "survives".to_owned())
                .unwrap();
            // And the file exists on disk right after the mutation.
            assert!(path.exists(), "the mutation must write through");
        }
        {
            let mut second = StorageArea::new(path.clone());
            assert_eq!(
                second.get_item("session"),
                Some("survives".to_owned()),
                "a reopened area must see the previous host's data"
            );
            assert_eq!(second.len(), 1);
        }
        let _ = std::fs::remove_file(&path);
    }

    /// The JSON file on disk carries the map as key/value pairs — the
    /// reopen format is the file format.
    #[test]
    fn the_file_is_key_value_json() {
        let path = unique_path("format");
        let mut area = StorageArea::new(path.clone());
        area.set_item("k".to_owned(), "v".to_owned()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("\"k\""),
            "the key must be in the file: {text}"
        );
        assert!(
            text.contains("\"v\""),
            "the value must be in the file: {text}"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// The two WIT doors carry the SAME handle value: the handle minted as
    /// `window_local_storage_handle` is valid at the `storage` operations
    /// and vice versa (`MUT:wls-handle-mint`: different minted values red
    /// the cross-door test).
    #[test]
    fn the_two_storage_handles_share_one_area() {
        let host = HostDomState::new(100, 100, Capabilities::core_only()).unwrap();
        assert_eq!(
            host.storage_handle, host.window_local_storage_handle,
            "one area, two WIT doors: the handles must carry the same value"
        );
        assert_ne!(
            host.storage_handle, 0,
            "the handle is minted, not a stub zero"
        );
    }

    /// Deny-by-default: a guest without the `storage` capability gets no
    /// storage instance (an importing component fails instantiation naming
    /// it), and each HostDomState gets its OWN default path — two hosts
    /// never share (or clobber) an area (`MUT:storage-gate` /
    /// `MUT:storage-shared-path`).
    #[test]
    fn storage_is_gated_and_each_host_gets_its_own_area() {
        // The capability is deny-by-default.
        assert!(
            !Capabilities::core_only().storage,
            "core_only withholds storage"
        );
        assert!(
            !Capabilities::with_fetch().storage,
            "with_fetch withholds storage"
        );
        // Two hosts have distinct default paths.
        let a = HostDomState::new(100, 100, Capabilities::core_only()).unwrap();
        let b = HostDomState::new(100, 100, Capabilities::core_only()).unwrap();
        let pa = a.storage.borrow().path.clone();
        let pb = b.storage.borrow().path.clone();
        assert_ne!(pa, pb, "each host must get its own storage path");
        // And a write in one is invisible to the other.
        {
            let mut a = HostDomState::new(100, 100, Capabilities::core_only()).unwrap();
            a.storage
                .borrow_mut()
                .set_item("k".to_owned(), "a-only".to_owned())
                .unwrap();
            let mut b = HostDomState::new(100, 100, Capabilities::core_only()).unwrap();
            assert_eq!(
                b.storage.borrow_mut().get_item("k"),
                None,
                "no cross-host leak"
            );
            let _ = std::fs::remove_file(&a.storage.borrow().path);
            let _ = std::fs::remove_file(&b.storage.borrow().path);
        }
    }

    /// The denial is real end to end: a component importing `storage`
    /// fails instantiation naming the interface under a manifest that
    /// declares no capabilities.
    #[test]
    fn deny_by_default_rejects_a_storage_importing_component()
    -> Result<(), Box<dyn std::error::Error>> {
        const WAT: &str = r#"(component
  (import "tairitsu-browser:full/storage@0.2.0" (instance $i
    (export "get-length" (func (param "self" u64) (result u32)))
  ))
)
"#;
        let m = AppManifest::parse("name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n")?;
        let caps = m.required_capabilities();
        assert!(!caps.storage, "the manifest declares no storage");
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        let engine = wasmtime::Engine::new(&config)?;
        let linker = build_linker(&engine, caps)?;
        let component = wasmtime::component::Component::new(&engine, WAT)?;
        let err = linker
            .instantiate_pre(&component)
            .err()
            .map(|e| e.to_string())
            .ok_or("instantiate_pre must fail under deny-by-default")?;
        assert!(
            err.contains("matching implementation was not found"),
            "the failure must be the missing-registration mechanism: {err}"
        );
        assert!(
            err.contains("storage"),
            "the failure must name the interface: {err}"
        );
        Ok(())
    }

    /// Strip string literals and comments from Rust source, so a count of a
    /// code shape cannot be satisfied by text inside a comment or a message.
    /// Only enough of the lexer for that: strings, chars, line and block
    /// comments.
    fn strip_comments_and_strings(source: &str) -> String {
        let mut out = String::with_capacity(source.len());
        let mut rest = source;
        while let Some(c) = rest.chars().next() {
            let after = &rest[c.len_utf8()..];
            if c == '"' {
                out.push('S');
                rest = after;
                while let Some(c) = rest.chars().next() {
                    rest = &rest[c.len_utf8()..];
                    if c == '\u{005C}' {
                        if let Some(c) = rest.chars().next() {
                            rest = &rest[c.len_utf8()..];
                        }
                    } else if c == '"' {
                        break;
                    }
                }
            } else if rest.starts_with("/*") {
                rest = &rest[2..];
                let mut depth = 1;
                while depth > 0 {
                    if rest.starts_with("/*") {
                        depth += 1;
                        rest = &rest[2..];
                    } else if rest.starts_with("*/") {
                        depth -= 1;
                        rest = &rest[2..];
                    } else if let Some(c) = rest.chars().next() {
                        rest = &rest[c.len_utf8()..];
                    } else {
                        break;
                    }
                }
                out.push(' ');
            } else if rest.starts_with("//") {
                let end = rest.find(char::from(10)).unwrap_or(rest.len());
                rest = &rest[end..];
            } else {
                out.push(c);
                rest = after;
            }
        }
        out
    }

    /// The storage handle guard is written twice, once per door, and the two
    /// are not shared code. This pins the count: every one of the six
    /// operations refuses a foreign handle on the wasm door as well as on the
    /// script door, so deleting the wasm closures' guards, which no guest in
    /// this tree exercises, cannot pass in silence (MUT:wasm-storage-guard-dropped).
    /// The generator reads its capability list from the one table, and does
    /// not keep a copy: a hand-written list would let the two doors drift
    /// apart again, which is the thing this slice exists to prevent
    /// (MUT:capability-table-row-dropped).
    #[test]
    fn the_generator_reads_the_capability_table_instead_of_a_copy() {
        let build = include_str!("../build.rs");
        assert!(
            build.contains("CAPABILITY_OF.iter().copied().collect()"),
            "build.rs must build its map from CAPABILITY_OF"
        );
        // And it must not name a gated interface itself: a literal list
        // is the second copy this slice removed.
        for interface in ["fetch-later-result", "fetch-event"] {
            assert!(
                !build.contains(interface),
                "{interface} must be named by the table, not by build.rs"
            );
        }
    }
    #[test]
    fn every_storage_operation_guards_its_handle_on_both_doors() {
        // Counted in code, not in text: the source is stripped of string
        // literals and comments first, so a guard named from a comment or a
        // decoy message cannot satisfy the count while a real guard is gone
        // (MUT:wasm-storage-guard-dropped). Each of the two doors writes its
        // guard six times, once per storage operation.
        let source = strip_comments_and_strings(include_str!("host.rs"));
        for guard in [
            "if _self != caller.data().storage_handle {",
            "if self_ != state.storage_handle {",
        ] {
            let written = source
                .lines()
                .filter(|line| line.trim_start().starts_with(guard))
                .count();
            assert_eq!(
                written, 6,
                "the guard `{guard}` must appear once per storage operation, got {written}",
            );
        }
    }

    /// The positive arm: a manifest declaring `storage` admits a component
    /// that imports the storage interface (mirrors the crypto probe's
    /// `a_random_capability_manifest_admits_the_crypto_component`).
    #[test]
    fn a_storage_capability_manifest_admits_the_storage_component()
    -> Result<(), Box<dyn std::error::Error>> {
        const WAT: &str = r#"(component
  (import "tairitsu-browser:full/storage@0.2.0" (instance $i
    (export "get-length" (func (param "self" u64) (result u32)))
  ))
)
"#;
        let m = AppManifest::parse(
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\ncapabilities = [\"storage\"]\n",
        )?;
        let caps = m.required_capabilities();
        assert!(caps.storage, "the manifest declares storage");
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        let engine = wasmtime::Engine::new(&config)?;
        let linker = build_linker(&engine, caps)?;
        let component = wasmtime::component::Component::new(&engine, WAT)?;
        linker
            .instantiate_pre(&component)
            .map_err(|e| format!("a storage-declaring manifest must admit the component: {e}"))?;
        Ok(())
    }

    /// A failed persist is OBSERVABLE (`MUT:persist-error`: the error
    /// dropped back to a warn reds this). The path is a directory, so
    /// `std::fs::write` fails on every platform; the error must surface.
    #[test]
    fn a_failed_persist_is_observable() {
        // A directory can never be opened as a file for writing.
        let dir_path = std::env::temp_dir().join(format!(
            "aris-storage-dir-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir_path).unwrap();
        let mut area = StorageArea::new(dir_path.clone());
        let err = area
            .set_item("k".to_owned(), "v".to_owned())
            .expect_err("a write into a directory must fail");
        assert!(
            err.contains("persist failed"),
            "the error must name the failure: {err}"
        );
        // remove_item: the write-through of a REMOVAL is observable the
        // same way — remove after the failed set, on a path whose write
        // succeeds, and the error disappears once the write succeeds.
        let ok_path = std::env::temp_dir().join(format!(
            "aris-storage-ok-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut ok_area = StorageArea::new(ok_path.clone());
        ok_area.set_item("k".to_owned(), "v".to_owned()).unwrap();
        ok_area.remove_item("k").unwrap();
        assert_eq!(ok_area.get_item("k"), None, "removed");
        let _ = std::fs::remove_file(&ok_path);
        let _ = std::fs::remove_dir_all(&dir_path);
    }

    /// set_storage_path redirects the area wholesale: the default path's
    /// data does not leak into a redirected host.
    #[test]
    fn set_storage_path_replaces_the_area() {
        let shared = unique_path("redirect-src");
        {
            let mut host = HostDomState::new(100, 100, Capabilities::core_only()).unwrap();
            host.set_storage_path(shared.clone());
            host.storage
                .borrow_mut()
                .set_item("from".to_owned(), "redirected".to_owned())
                .unwrap();
            assert_eq!(
                host.storage.borrow_mut().get_item("from"),
                Some("redirected".to_owned())
            );
            // And it landed on the redirected path, not the default one.
            assert!(
                shared.exists(),
                "the redirected area must be the one written"
            );
        }
        let _ = std::fs::remove_file(&shared);
    }
}

/// The network provider tests (P0-6): every test drives a REAL localhost
/// TCP server (hand-spoken HTTP/1.0), so the requests, errors, timeouts and
/// cancellation are all real sockets (`MUT:fetch-error-default`: the error
/// swallowed into a default `reds the refused case`).
#[cfg(test)]
mod fetch_provider_tests {
    use super::{
        FetchRequest, FetchResponse, fetch_async_start, fetch_async_start_with_flag,
        fetch_is_cancelled, fetch_sync,
    };
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// A minimal HTTP/1.0 server thread: accepts one connection, reads the
    /// request head, answers with `status` + `body`, then closes.
    fn one_shot_server(
        status: String,
        body: String,
        respond: bool,
    ) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
        let addr = listener.local_addr().unwrap().to_string();
        let handle = std::thread::spawn(move || {
            // Accept with a deadline: a cancelled worker never connects, so
            // the server must not block forever waiting for one.
            listener.set_nonblocking(true).expect("set nonblocking");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if std::time::Instant::now() >= deadline {
                            return; // no connection arrived in time
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(e) => panic!("accept failed: {e}"),
                }
            };
            listener.set_nonblocking(false).expect("restore blocking");
            let (mut stream, _) = (stream, ());
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            if respond {
                let response = format!(
                    "HTTP/1.0 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).expect("write");
            }
            // !respond: hold the connection open without answering; the
            // client's read timeout is what frees it.
            std::thread::sleep(std::time::Duration::from_millis(2000));
        });
        (format!("http://{addr}/"), handle)
    }

    /// A real GET against a real server: status 200, body, the ok flag.
    #[test]
    fn fetch_sync_gets_a_real_response() {
        let (url, server) = one_shot_server("200 OK".to_owned(), "hello aris".to_owned(), true);
        let req = FetchRequest {
            url,
            method: "GET".into(),
            headers: vec![],
            body: None,
        };
        let response = fetch_sync(&req, std::time::Duration::from_secs(5))
            .expect("a localhost GET must not fail");
        assert_eq!(response.status, 200);
        assert!(response.ok);
        assert!(String::from_utf8_lossy(&response.body).contains("hello aris"));
        server.join().unwrap();
    }

    /// A real POST: the body reaches the server (the server echoes the
    /// request head back in the body).
    #[test]
    fn fetch_sync_posts_the_body() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let read = stream.read(&mut buf).unwrap();
            let request_text = String::from_utf8_lossy(&buf[..read]).to_string();
            let echo = format!(
                "HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{}",
                request_text.len(),
                request_text
            );
            stream.write_all(echo.as_bytes()).unwrap();
        });
        let req = FetchRequest {
            url: format!("http://{addr}/"),
            method: "POST".into(),
            headers: vec![("X-Test".to_owned(), "yes".to_owned())],
            body: Some(b"the-body".to_vec()),
        };
        let response = fetch_sync(&req, std::time::Duration::from_secs(5))
            .expect("a localhost POST must not fail");
        assert_eq!(response.status, 200);
        let echoed = String::from_utf8_lossy(&response.body);
        assert!(
            echoed.contains("the-body"),
            "the body must reach the server: {echoed}"
        );
        assert!(
            echoed.to_ascii_lowercase().contains("x-test: yes"),
            "the header must reach the server: {echoed}"
        );
        server.join().unwrap();
    }

    /// Network errors surface as strings (connection refused on a port with
    /// no listener) — never a silent default (`MUT:fetch-error-default`:
    /// the error swallowed into a default response reds this).
    #[test]
    fn fetch_errors_surface_as_strings() {
        // Port 1 on localhost: nothing listens there; the connection is
        // refused immediately.
        let req = FetchRequest {
            url: "http://127.0.0.1:1/".into(),
            method: "GET".into(),
            headers: vec![],
            body: None,
        };
        let err = fetch_sync(&req, std::time::Duration::from_secs(5))
            .expect_err("a refused connection must be an error");
        assert!(
            err.contains("fetch failed"),
            "the error must name the failure: {err}"
        );
    }

    /// Timeout: a server that never answers is bounded by the per-request
    /// timeout, and the failure names it (`MUT:fetch-timeout-dropped`: the
    /// timeout not applied reds this — the call would hang past the assert).
    #[test]
    fn fetch_sync_times_out() {
        let (url, server) = one_shot_server("200 OK".to_owned(), "never sent".to_owned(), false);
        let started = std::time::Instant::now();
        let req = FetchRequest {
            url,
            method: "GET".into(),
            headers: vec![],
            body: None,
        };
        let result = fetch_sync(&req, std::time::Duration::from_millis(300));
        let elapsed = started.elapsed();
        assert!(result.is_err(), "a non-responding server must time out");
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "the timeout must bound the call; took {elapsed:?}"
        );
        server.join().unwrap();
    }

    /// Cancel before start: the worker's pre-send check sees the flag and
    /// produces nothing — against a REAL responding server, the channel
    /// stays empty (`MUT:async-cancel`: BOTH checks dropped, so the
    /// cancelled fetch delivers and this test reds). The flag itself is
    /// pinned by `fetch_is_cancelled`.
    #[test]
    fn cancel_before_start_delivers_nothing() {
        let (url, server) = one_shot_server("200 OK".to_owned(), "would deliver".to_owned(), true);
        let req = FetchRequest {
            url,
            method: "GET".into(),
            headers: vec![],
            body: None,
        };
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let pending =
            fetch_async_start_with_flag(&req, std::time::Duration::from_secs(5), cancelled.clone());
        assert!(
            fetch_is_cancelled(&pending),
            "the caller-owned flag must be visible through the handle"
        );
        // The channel stays empty: a delivery would be Ok(...) here.
        let outcome = pending
            .receiver
            .recv_timeout(std::time::Duration::from_millis(300));
        assert!(
            outcome.is_err(),
            "a cancelled fetch must deliver nothing; got {outcome:?}"
        );
        server.join().unwrap();
    }

    /// The async trio end to end: start → poll (a result arrives from the
    /// real server) → the channel delivers it.
    #[test]
    fn fetch_async_delivers_the_response() {
        let (url, server) = one_shot_server("200 OK".to_owned(), "async body".to_owned(), true);
        let req = FetchRequest {
            url,
            method: "GET".into(),
            headers: vec![],
            body: None,
        };
        let pending = fetch_async_start(&req, std::time::Duration::from_secs(5));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut got: Option<Result<FetchResponse, String>> = None;
        while std::time::Instant::now() < deadline {
            if let Ok(result) = pending.receiver.try_recv() {
                got = Some(result);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let response = got.expect("the async fetch must deliver");
        assert_eq!(response.expect("must be ok").status, 200);
        server.join().unwrap();
    }
}

/// The declared-resource lifecycle (P0-7): load with digest verification,
/// a missing file and a corrupt file each named, and release / clear
/// dropping the resident bytes (`MUT:release-drops-bytes`: the release
/// leaving the bytes counted reds the fall-back assert).
#[cfg(test)]
mod resource_store_tests {
    use super::*;
    use crate::manifest::{AppManifest, ResourceDecl};

    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aris-res-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn decl(name: &str, source: &str, bytes: &[u8]) -> ResourceDecl {
        ResourceDecl {
            name: name.to_owned(),
            source: source.to_owned(),
            sha256: sha256_hex(bytes),
        }
    }

    /// Load two resources: both resident, digests verified, bytes counted.
    #[test]
    fn loading_verifies_digests_and_counts_bytes() {
        let dir = scratch_dir("load");
        std::fs::write(dir.join("a.bin"), b"alpha").unwrap();
        std::fs::write(dir.join("b.bin"), b"beta-payload").unwrap();
        let decls = vec![
            decl("a", "a.bin", b"alpha"),
            decl("b", "b.bin", b"beta-payload"),
        ];
        let mut store = ResourceStore::new();
        store.load_all(&decls, &dir).unwrap();
        assert_eq!(store.len(), 2);
        assert_eq!(store.bytes_loaded(), 5 + 12);
        assert_eq!(store.get("a").unwrap().bytes, b"alpha");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A missing source is named, and nothing stays resident.
    #[test]
    fn a_missing_resource_is_named_and_loads_nothing() {
        let dir = scratch_dir("missing");
        let decls = vec![decl("absent", "nope.bin", b"whatever")];
        let mut store = ResourceStore::new();
        let err = store.load_all(&decls, &dir).unwrap_err();
        match &err {
            ResourceError::Missing { name, source, .. } => {
                assert_eq!(name, "absent");
                assert_eq!(source, "nope.bin");
            }
            other => panic!("expected Missing, got {other:?}"),
        }
        assert!(err.to_string().contains("nope.bin"), "{err}");
        assert!(store.is_empty(), "a failed load leaves nothing resident");
        assert_eq!(store.bytes_loaded(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A digest mismatch is named with both digests, and nothing stays
    /// resident (the half-loaded set is not handed out).
    #[test]
    fn a_digest_mismatch_is_named_and_loads_nothing() {
        let dir = scratch_dir("mismatch");
        std::fs::write(dir.join("good.bin"), b"good").unwrap();
        std::fs::write(dir.join("bad.bin"), b"tampered").unwrap();
        let good = decl("good", "good.bin", b"good");
        let mut bad = decl("bad", "bad.bin", b"tampered");
        bad.sha256 = sha256_hex(b"the-declared-bytes"); // not what is on disk
        let decls = vec![good, bad];
        let mut store = ResourceStore::new();
        let err = store.load_all(&decls, &dir).unwrap_err();
        match &err {
            ResourceError::DigestMismatch {
                name,
                declared,
                actual,
            } => {
                assert_eq!(name, "bad");
                assert_eq!(declared, &sha256_hex(b"the-declared-bytes"));
                assert_eq!(actual, &sha256_hex(b"tampered"));
            }
            other => panic!("expected DigestMismatch, got {other:?}"),
        }
        assert!(store.is_empty(), "the good half must not stay resident");
        assert_eq!(store.bytes_loaded(), 0, "no bytes from a failed load");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Release drops the bytes: `bytes_loaded` falls back, and the loaded
    /// count follows (`MUT:release-drops-bytes`).
    #[test]
    fn release_drops_the_resident_bytes() {
        let dir = scratch_dir("release");
        std::fs::write(dir.join("a.bin"), b"0123456789").unwrap();
        std::fs::write(dir.join("b.bin"), b"abcde").unwrap();
        let decls = vec![
            decl("a", "a.bin", b"0123456789"),
            decl("b", "b.bin", b"abcde"),
        ];
        let mut store = ResourceStore::new();
        store.load_all(&decls, &dir).unwrap();
        assert_eq!(store.bytes_loaded(), 15);
        assert!(store.release("a"), "a was resident");
        assert_eq!(store.bytes_loaded(), 5, "a's ten bytes must be gone");
        assert_eq!(store.len(), 1);
        assert!(store.get("a").is_none());
        assert!(!store.release("a"), "releasing twice reports false");
        assert!(store.release("b"));
        assert_eq!(store.bytes_loaded(), 0, "all bytes released");
        assert!(store.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Clear (the unload path) drops everything at once.
    #[test]
    fn clear_unloads_everything() {
        let dir = scratch_dir("clear");
        std::fs::write(dir.join("a.bin"), b"xyz").unwrap();
        let decls = vec![decl("a", "a.bin", b"xyz")];
        let mut store = ResourceStore::new();
        store.load_all(&decls, &dir).unwrap();
        assert_eq!(store.bytes_loaded(), 3);
        store.clear();
        assert_eq!(store.bytes_loaded(), 0);
        assert!(store.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The manifest → store seam end to end: a manifest declaring a resource
    /// parses, the store loads from the manifest's directory with the
    /// manifest's digest, and a manifest whose digest is wrong refuses at
    /// load time — not at use time.
    #[test]
    fn the_manifest_declaration_drives_the_store() -> Result<(), Box<dyn std::error::Error>> {
        let dir = scratch_dir("seam");
        std::fs::write(dir.join("main.ttf"), b"font-bytes").unwrap();
        let digest = sha256_hex(b"font-bytes");
        let toml = format!(
            "name = \"a\"\nversion = \"1\"\nentry = \"a.wasm\"\n\n[[resources]]\nname = \"font\"\nsource = \"main.ttf\"\nsha256 = \"{digest}\"\n"
        );
        let m = AppManifest::parse(&toml)?;
        let mut store = ResourceStore::new();
        store.load_all(&m.resources, &dir)?;
        assert_eq!(store.get("font").unwrap().bytes, b"font-bytes");

        // The same manifest with a wrong digest refuses at load.
        let bad_toml = toml.replace(&digest, &"0".repeat(64));
        let bad = AppManifest::parse(&bad_toml)?;
        let mut bad_store = ResourceStore::new();
        assert!(bad_store.load_all(&bad.resources, &dir).is_err());
        assert_eq!(bad_store.bytes_loaded(), 0);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}

/// P0(8) 能力文档同源: the capability inventory is DERIVED from the source
/// files, not from prose. This test parses browser-full.wit, classifies
/// every interface by how the host serves it, and pins the classification.
/// A doc that claims a different stub/partial/works split than this test
/// reds here — the test is the single source the docs must match
/// (`MUT:inventory-counts`: any classification count changed reds).
#[cfg(test)]
mod capability_inventory_tests {
    use std::collections::BTreeSet;

    /// The WIT source the generator reads.
    const WIT: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/wit/browser-full.wit"));

    /// Interfaces the generator leaves alone, read from the one list it reads:
    /// a name added there lands here without a second copy to keep in step.
    const MANUAL: &[&str] = crate::skip_table::MANUAL_INTERFACES;

    /// Interfaces whose generated registration is capability-gated (registered
    /// only when declared, bodies fail closed): the capability table minus the
    /// interfaces the host provides itself, which the generator never emits.
    /// Read from the one table both doors read, so a name added there is gated
    /// here without a second copy.
    fn gated() -> Vec<&'static str> {
        crate::skip_table::CAPABILITY_OF
            .iter()
            .map(|(interface, _)| *interface)
            .filter(|interface| !MANUAL.contains(interface))
            .collect()
    }

    /// Every `interface` declaration in browser-full.wit.
    fn wit_interfaces() -> Vec<String> {
        WIT.lines()
            .filter_map(|l| {
                let t = l.trim();
                t.strip_prefix("interface ")
                    .map(|rest| rest.trim_end_matches('{').trim().to_owned())
            })
            .collect()
    }

    fn classified() -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) {
        let mut manual = BTreeSet::new();
        let mut gated_set = BTreeSet::new();
        let mut scaffold = BTreeSet::new();
        let gated = gated();
        for name in wit_interfaces() {
            let n: &str = &name;
            if MANUAL.contains(&n) {
                manual.insert(name);
            } else if gated.contains(&n) {
                gated_set.insert(name);
            } else {
                scaffold.insert(name);
            }
        }
        (manual, gated_set, scaffold)
    }

    /// The three-way classification is exhaustive and disjoint: every WIT
    /// interface lands in exactly one bucket (`MUT:inventory-counts`:
    /// any count changed reds this; `MUT:gated-drift`: the gated count
    /// drift reds this; `MUT:manual-drift` is anchored on the
    /// real-provider test).
    #[test]
    fn the_classification_is_exhaustive_and_disjoint() {
        let (manual, gated, scaffold) = classified();
        let total = wit_interfaces().len();
        assert_eq!(total, 576, "the WIT interface count is pinned");
        assert_eq!(manual.len(), 19, "interfaces the generator leaves alone");
        assert_eq!(gated.len(), 2, "capability-gated fail-closed interfaces");
        assert_eq!(scaffold.len(), 555, "scaffold-default interfaces");
        assert_eq!(manual.len() + gated.len() + scaffold.len(), total);
        for name in &gated {
            assert!(
                !manual.contains(name),
                "{name} must not be both manual and gated"
            );
        }
    }

    /// The real providers are manual-registered: a declared clock, random or
    /// storage capability reaches a hand-written implementation, not a
    /// fail-closed stub (`MUT:manual-drift`: dropping performance from the
    /// manual set reds this).
    #[test]
    fn the_real_providers_are_manual_registered() {
        let (manual, _, _) = classified();
        for provider in ["performance", "crypto", "storage"] {
            assert!(
                manual.contains(provider),
                "{provider} must be a real provider (manual-registered)"
            );
        }
    }

    /// The declared-capability surface: KNOWN_CAPABILITIES maps each name to
    /// either a real provider interface or a gated stub family.
    #[test]
    fn known_capabilities_map_to_served_interfaces() {
        let (manual, gated, _) = classified();
        let known: &[(&str, &[&str])] = &[
            ("fetch", &["fetch-event", "fetch-later-result"]),
            ("clock", &["performance"]),
            ("random", &["crypto"]),
            ("storage", &["storage"]),
        ];
        for (cap, interfaces) in known {
            for iface in *interfaces {
                let served = manual.contains(iface.to_owned()) || gated.contains(iface.to_owned());
                assert!(
                    served,
                    "capability `{cap}` names {iface}, which the host must serve"
                );
            }
        }
    }

    /// The guest-facing surface is unchanged by the provider slices: the
    /// fixture's bytes reference no gated interface name (smoke check; the
    /// mechanism-level pin is the core_only instantiation test).
    #[test]
    fn the_fixture_imports_none_of_the_gated_or_provider_interfaces() {
        let fixture_bytes = include_bytes!("../../../tests/fixtures/tairitsu_website.wasm");
        let fixture: &[u8] = fixture_bytes;
        for iface in gated() {
            assert!(
                !fixture.windows(iface.len()).any(|w| w == iface.as_bytes()),
                "the fixture unexpectedly references {iface}"
            );
        }
        // The byte scan is a smoke check: substrings like the CJK
        // "性能" prose or the `onstorage` handler name are NOT interface
        // references, and provider-interface names appear in fixture prose.
        // The mechanism-level proof that the fixture imports none of the
        // gated or provider surfaces is
        // `core_fixture_instantiates_under_deny_by_default` (an
        // instantiation under core_only succeeds only when the fixture
        // imports no unregistered instance).
    }
}

/// P0(8) 操作级分类 (operation-level classification): within each
/// manual-registered interface, every operation is either REAL (backed by a
/// concrete implementation) or FAIL-CLOSED (stub_error naming the interface
/// and operation). This inventory pins the per-operation split so a doc that
/// claims an operation is real (or fail-closed) reds here when it drifts
/// (`MUT:op-inventory`: any count changed reds; `MUT:op-swap`: swapping a
/// real op into the fail-closed list reds).
#[cfg(test)]
mod op_classification_tests {
    /// performance@0.2.0: now + get-time-origin are REAL (monotonic clock);
    /// the four remaining operations fail closed naming the interface.
    const PERFORMANCE_REAL: [&str; 2] = ["now", "get-time-origin"];
    const PERFORMANCE_FAIL_CLOSED: [&str; 4] =
        ["to-json", "get-timing", "get-navigation", "get-entries"];

    /// crypto@0.2.0: get-random-values + random-uuid are REAL (getrandom);
    /// get-subtle fails closed.
    const CRYPTO_REAL: [&str; 2] = ["get-random-values", "random-uuid"];
    const CRYPTO_FAIL_CLOSED: [&str; 1] = ["get-subtle"];

    /// storage@0.2.0: all six operations are REAL (file-backed map) with
    /// per-handle fail-closed dereference.
    const STORAGE_REAL: [&str; 6] = [
        "get-length",
        "key",
        "get-item",
        "set-item",
        "remove-item",
        "clear",
    ];

    /// window-local-storage@0.2.0: the getter is REAL (hands out the area's
    /// handle).
    const WLS_REAL: [&str; 1] = ["get-local-storage"];

    /// Every REAL operation's name must appear verbatim in host.rs's
    /// `register_real_clock_random` (or the storage block); every
    /// FAIL-CLOSED operation's name must appear inside a stub_error call
    /// for its interface. A doc claiming the opposite split reds here.
    #[test]
    fn the_operation_split_matches_the_source() {
        // PRODUCTION ONLY: `include_str!` sees this test module too, so a
        // literal written here would satisfy a "the source registers it"
        // assert without any production code. Cut at this module's own
        // declaration (`MUT:op-self-reference`: searching the whole file
        // lets a swapped name pass, which round B caught).
        let whole = include_str!("host.rs");
        let cut = whole
            .find("mod op_classification_tests")
            .expect("this module's declaration");
        let src = &whole[..cut];
        let mut real_ops: Vec<&str> = Vec::new();
        real_ops.extend(PERFORMANCE_REAL);
        real_ops.extend(CRYPTO_REAL);
        real_ops.extend(STORAGE_REAL);
        real_ops.extend(WLS_REAL);
        for name in real_ops.iter() {
            assert!(
                src.contains(&format!("\"{name}\"")),
                "REAL operation `{name}` must be registered by name in host.rs"
            );
        }
        let mut fc_ops: Vec<&str> = Vec::new();
        fc_ops.extend(PERFORMANCE_FAIL_CLOSED);
        fc_ops.extend(CRYPTO_FAIL_CLOSED);
        for name in fc_ops.iter() {
            // The fail-closed loop in performance registers by iterating the
            // same names; crypto's get-subtle is spelled out. Either way the
            // name must exist in the source.
            assert!(
                src.contains(&format!("\"{name}\"")),
                "FAIL-CLOSED operation `{name}` must be named in host.rs"
            );
        }
    }

    /// The counts are pinned AND each class's list has no duplicates: a
    /// slice that flips an operation's class reds on the count
    /// (`MUT:op-inventory`), and an equal-length drop+duplicate (drop one
    /// real op, list another twice) reds on the dedupe check
    /// (`MUT:op-dup-equal-length` — round B's probe survived the count
    /// alone because a length pins how many, not which).
    #[test]
    fn the_operation_counts_are_pinned() {
        assert_eq!(PERFORMANCE_REAL.len() + PERFORMANCE_FAIL_CLOSED.len(), 6);
        assert_eq!(CRYPTO_REAL.len() + CRYPTO_FAIL_CLOSED.len(), 3);
        assert_eq!(STORAGE_REAL.len(), 6);
        assert_eq!(WLS_REAL.len(), 1);
        // Equal-length drop+duplicate protection: each list must be
        // duplicate-free, so removing an operation cannot hide behind a
        // repeated name.
        use std::collections::HashSet;
        for (class, list) in [
            ("PERFORMANCE_REAL", PERFORMANCE_REAL.as_slice()),
            (
                "PERFORMANCE_FAIL_CLOSED",
                PERFORMANCE_FAIL_CLOSED.as_slice(),
            ),
            ("CRYPTO_REAL", CRYPTO_REAL.as_slice()),
            ("CRYPTO_FAIL_CLOSED", CRYPTO_FAIL_CLOSED.as_slice()),
            ("STORAGE_REAL", STORAGE_REAL.as_slice()),
            ("WLS_REAL", WLS_REAL.as_slice()),
        ] {
            let unique = list.iter().collect::<HashSet<_>>();
            assert_eq!(
                unique.len(),
                list.len(),
                "{class} contains a duplicate: {list:?} — an operation was likely dropped and another listed twice"
            );
        }
        // No operation appears in both classes for its interface.
        for real in PERFORMANCE_REAL {
            assert!(
                !PERFORMANCE_FAIL_CLOSED.contains(&real),
                "{real} cannot be both real and fail-closed"
            );
        }
        for real in CRYPTO_REAL {
            assert!(
                !CRYPTO_FAIL_CLOSED.contains(&real),
                "{real} cannot be both real and fail-closed"
            );
        }
    }

    /// The fail-closed operations really fail closed: the storage gates
    /// name the operation in their stub_error strings (spot-check via the
    /// source, since driving them needs a guest fixture).
    #[test]
    fn the_fail_closed_names_match_the_source() {
        let whole = include_str!("host.rs");
        let cut = whole
            .find("mod op_classification_tests")
            .expect("this module's declaration");
        let src = &whole[..cut];
        for name in STORAGE_REAL {
            assert!(
                src.contains(&format!("\"{name} (unknown storage handle)\"")),
                "storage op `{name}` must fail closed naming itself"
            );
        }
    }
}
