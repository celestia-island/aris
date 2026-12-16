//! The browser world's host functions, declared once and reachable through
//! two doors.
//!
//! A wasm guest imports `tairitsu-browser:full/<interface>` and wasmtime binds
//! each import to a typed closure. A script guest reaches the same function by
//! name through [`crate::host::world_function`], passing and receiving
//! [`HostVal`]s. Both doors come out of one `world_functions!` declaration
//! in `host.rs`, whose every entry is one plain `fn`: the wasm door calls it
//! from the typed closure wasmtime binds, the script door calls it through the
//! value codec. One body, one trace line, one argument order.
//!
//! Every declared function is on both doors, save those declared with the
//! `script` arm: those are on the script door alone, and the wasm door keeps
//! its hand-written closures for them (the storage area today). The rest of the
//! world is either hand-registered on the wasm door only
//! (`register_real_clock_random`: the clock and the random provider) or a
//! generated stub (`stubs.rs`), and absent from the table.

use crate::host::HostDomState;

/// A value crossing the script door.
#[derive(Debug, Clone, PartialEq)]
pub enum HostVal {
    /// No value (a function without a result).
    Unit,
    /// No argument: `undefined` or `null` where the WIT has an `option`. The one
    /// shape the script door produces for an absent value, whatever the
    /// parameter's type.
    None,
    /// A WIT `bool`.
    Bool(bool),
    /// A WIT `u64`, which is also how every handle travels.
    U64(u64),
    /// A WIT `string`.
    Str(String),
    /// A WIT `option<string>`.
    OptStr(Option<String>),
    /// A WIT `option<u64>`.
    OptU64(Option<u64>),
}

impl std::fmt::Display for HostVal {
    /// The value as the script guest spells it: a handle is a `bigint`, an absent value
    /// `undefined`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HostVal::None | HostVal::Unit | HostVal::OptStr(None) | HostVal::OptU64(None) => {
                write!(f, "undefined")
            }
            HostVal::Bool(flag) => write!(f, "{flag}"),
            HostVal::U64(number) | HostVal::OptU64(Some(number)) => write!(f, "{number}n"),
            HostVal::Str(text) | HostVal::OptStr(Some(text)) => write!(f, "{text:?}"),
        }
    }
}

/// How a declared parameter is read from the script door's arguments.
pub trait FromHostVal: Sized {
    /// Take `value` as this type, or say why it does not fit.
    fn from_host_val(value: &HostVal) -> Result<Self, String>;
}

/// How a declared result is offered to the script guest.
pub trait IntoHostVal {
    /// A WIT-level error (`result<_, string>`) travels back as `Err`.
    fn into_host_val(self) -> Result<HostVal, String>;
}

fn mismatch(wanted: &str, got: &HostVal) -> String {
    format!("expected {wanted}, got {got}")
}

impl FromHostVal for String {
    fn from_host_val(value: &HostVal) -> Result<Self, String> {
        match value {
            HostVal::Str(text) => Ok(text.clone()),
            other => Err(mismatch("a string", other)),
        }
    }
}

/// `option<T>`: an absent value, or a present one read as `T`.
impl<T: FromHostVal> FromHostVal for Option<T> {
    fn from_host_val(value: &HostVal) -> Result<Self, String> {
        match value {
            HostVal::None | HostVal::OptStr(None) | HostVal::OptU64(None) => Ok(None),
            HostVal::OptStr(Some(text)) => T::from_host_val(&HostVal::Str(text.clone())).map(Some),
            HostVal::OptU64(Some(number)) => T::from_host_val(&HostVal::U64(*number)).map(Some),
            other => T::from_host_val(other).map(Some),
        }
    }
}

impl FromHostVal for u64 {
    fn from_host_val(value: &HostVal) -> Result<Self, String> {
        match value {
            HostVal::U64(number) => Ok(*number),
            other => Err(mismatch("a bigint handle", other)),
        }
    }
}

impl FromHostVal for bool {
    fn from_host_val(value: &HostVal) -> Result<Self, String> {
        match value {
            HostVal::Bool(flag) => Ok(*flag),
            other => Err(mismatch("a boolean", other)),
        }
    }
}

impl IntoHostVal for () {
    fn into_host_val(self) -> Result<HostVal, String> {
        Ok(HostVal::Unit)
    }
}

impl IntoHostVal for (u64,) {
    fn into_host_val(self) -> Result<HostVal, String> {
        Ok(HostVal::U64(self.0))
    }
}

impl IntoHostVal for (Option<u64>,) {
    fn into_host_val(self) -> Result<HostVal, String> {
        Ok(HostVal::OptU64(self.0))
    }
}

impl IntoHostVal for (Option<String>,) {
    fn into_host_val(self) -> Result<HostVal, String> {
        Ok(HostVal::OptStr(self.0))
    }
}

impl IntoHostVal for (Result<u64, String>,) {
    fn into_host_val(self) -> Result<HostVal, String> {
        self.0.map(HostVal::U64)
    }
}

impl IntoHostVal for (Result<(), String>,) {
    fn into_host_val(self) -> Result<HostVal, String> {
        self.0.map(|()| HostVal::Unit)
    }
}

/// A WIT `u32`: the same `bigint` a `u64` is, refused when it does not fit.
impl FromHostVal for u32 {
    fn from_host_val(value: &HostVal) -> Result<Self, String> {
        match value {
            HostVal::U64(number) => {
                u32::try_from(*number).map_err(|_| format!("a u32, got {number}"))
            }
            other => Err(mismatch("a u32", other)),
        }
    }
}

impl IntoHostVal for (u32,) {
    fn into_host_val(self) -> Result<HostVal, String> {
        Ok(HostVal::U64(u64::from(self.0)))
    }
}

impl IntoHostVal for (Result<u32, String>,) {
    fn into_host_val(self) -> Result<HostVal, String> {
        self.0.map(|number| HostVal::U64(u64::from(number)))
    }
}

impl IntoHostVal for (Result<Option<String>, String>,) {
    fn into_host_val(self) -> Result<HostVal, String> {
        self.0.map(HostVal::OptStr)
    }
}

/// One declared host function, as the script door sees it.
pub struct WorldFn {
    /// The WIT interface, in kebab case (`"document"`).
    pub interface: &'static str,
    /// The WIT function name, in kebab case (`"create-element"`).
    pub name: &'static str,
    /// How many arguments the function takes, the host state aside.
    pub params: u8,
    /// The body the wasm door runs too. `args` must have `params` elements.
    pub call: fn(&mut HostDomState, &[HostVal]) -> Result<HostVal, String>,
}

/// Declare one interface's host functions and derive both doors from them.
///
/// ```ignore
/// world_functions! {
///     "document" => register_document / DOCUMENT_FNS {
///         ("create-element" fn create_element(
///             state: &mut HostDomState, local_name: String,
///         ) -> (u64,) {
///             (state.dom.create_element(&local_name),)
///         })
///     }
/// }
/// ```
///
/// expands to the `fn` of each entry, `register_document` (the typed closures
/// on the wasm door) and `DOCUMENT_FNS` (the same functions on the script door).
///
/// One entry is a parenthesised group: the WIT name, `fn`, an identifier, the
/// parameter list, `->`, the result type and the body block.
///
/// - the first parameter is the host state;
/// - parameters end with a comma, also the last one;
/// - the result is `()` or a one-element tuple: the shape wasmtime's
///   `func_wrap` takes, so the wasm closure returns it as written.
macro_rules! world_functions {
    (
        $(#[$meta:meta])*
        $interface:literal => $register:ident / $entries:ident {
            $( $item:tt )*
        }
    ) => {
        $( $crate::world::world_functions!(@body $item); )*
        $(#[$meta])*
        pub(crate) fn $register(
            linker: &mut wasmtime::component::Linker<crate::host::HostDomState>,
        ) -> anyhow::Result<()> {
            let mut instance = linker
                .instance(concat!("tairitsu-browser:full/", $interface, "@0.2.0"))?;
            $( $crate::world::world_functions!(@wasm instance, $item); )*
            Ok(())
        }
        $(#[$meta])*
        pub(crate) static $entries: &[$crate::world::WorldFn] = &[
            $( $crate::world::world_functions!(@door $interface, $item), )*
        ];
    };
    // The script door alone: the `fn` of each entry and the table, and no
    // wasm registration. For an interface whose WIT shape the wasm arm cannot
    // express (a bare `u32` where the script door answers `Err` on a bad
    // handle), the wasm door keeps its hand-written closures and this arm
    // keeps the body shared with the script door.
    (
        $(#[$meta:meta])*
        script $interface:literal => $entries:ident {
        $( $item:tt )*
    }) => {
        $( $crate::world::world_functions!(@body $item); )*
        $(#[$meta])*
        pub(crate) static $entries: &[$crate::world::WorldFn] = &[
            $( $crate::world::world_functions!(@door $interface, $item), )*
        ];
    };
    (@body
        ($wit:tt fn $name:ident ($state:ident : $state_ty:ty, $($arg:ident : $ty:ty,)*) -> $ret:ty { $($body:tt)* })
    ) => {
        fn $name($state: $state_ty, $($arg: $ty,)*) -> $ret { $($body)* }
    };
    (@wasm $instance:ident,
        ($wit:tt fn $name:ident ($state:ident : $state_ty:ty, $($arg:ident : $ty:ty,)*) -> $ret:ty { $($body:tt)* })
    ) => {
        $instance.func_wrap(
            $wit,
            |mut __caller: wasmtime::StoreContextMut<'_, crate::host::HostDomState>,
             ($($arg,)*): ($($ty,)*)|
             -> ::core::result::Result<$ret, wasmtime::Error> {
                Ok($name(__caller.data_mut(), $($arg),*))
            },
        )?;
    };
    (@door $interface:literal,
        ($wit:tt fn $name:ident ($state:ident : $state_ty:ty, $($arg:ident : $ty:ty,)*) -> $ret:ty { $($body:tt)* })
    ) => {{
        const __ARITY: usize = 0 $(+ { let _ = stringify!($arg); 1 })*;
        $crate::world::WorldFn {
            interface: $interface,
            name: $wit,
            params: __ARITY as u8,
            call: |state, args| {
                if args.len() != __ARITY {
                    return Err(format!(
                        "{}.{} takes {} argument(s), got {}",
                        $interface,
                        $wit,
                        __ARITY,
                        args.len()
                    ));
                }
                #[allow(unused_mut, unused_variables)]
                let mut __index = 0usize;
                $(
                    let $arg =
                        <$ty as $crate::world::FromHostVal>::from_host_val(&args[__index])?;
                    __index += 1;
                )*
                <$ret as $crate::world::IntoHostVal>::into_host_val($name(state, $($arg),*))
            },
        }
    }};
}
pub(crate) use world_functions;

#[cfg(test)]
mod tests {
    use super::{FromHostVal, HostVal, IntoHostVal};
    use crate::host::{Capabilities, HostDomState, LifecycleState, world_function, world_table};
    use crate::limits::Limits;

    fn state() -> HostDomState {
        HostDomState::with_limits(64, 64, Capabilities::core_only(), Limits::default())
    }

    /// Call `interface.name` on the script door; the function must be declared.
    fn call(
        state: &mut HostDomState,
        interface: &str,
        name: &str,
        args: &[HostVal],
    ) -> Result<HostVal, String> {
        let function = world_function(interface, name)
            .unwrap_or_else(|| panic!("{interface}.{name} is not declared"));
        (function.call)(state, args)
    }

    fn u64_of(value: HostVal) -> u64 {
        match value {
            HostVal::U64(number) => number,
            other => panic!("expected a u64, got {other:?}"),
        }
    }

    fn some_u64(value: HostVal) -> u64 {
        match value {
            HostVal::OptU64(Some(number)) => number,
            other => panic!("expected a u64, got {other:?}"),
        }
    }

    use crate::skip_table::{MANUAL_FUNCTIONS, MANUAL_INTERFACES};

    /// A WIT `u32` crosses as the `bigint` a `u64` does, and is
    /// refused by name when it does not fit.
    #[test]
    fn a_u32_crosses_as_a_bigint_and_refuses_what_does_not_fit() {
        assert_eq!(u32::from_host_val(&HostVal::U64(7)).unwrap(), 7);
        assert!(u32::from_host_val(&HostVal::U64(u64::from(u32::MAX) + 1)).is_err());
        assert!(u32::from_host_val(&HostVal::Str("7".into())).is_err());
        assert_eq!(
            <(u32,) as IntoHostVal>::into_host_val((u32::MAX,)).unwrap(),
            HostVal::U64(u64::from(u32::MAX))
        );
    }

    /// The two result shapes storage answers with: a WIT-level error comes back
    /// as `Err`, a present option as its value, an absent one as `undefined`.
    #[test]
    fn the_storage_result_shapes_cross() {
        assert_eq!(
            <(Result<u32, String>,) as IntoHostVal>::into_host_val((Ok(3),)).unwrap(),
            HostVal::U64(3)
        );
        assert!(
            <(Result<u32, String>,) as IntoHostVal>::into_host_val((Err("no".into()),)).is_err()
        );
        assert_eq!(
            <(Result<Option<String>, String>,) as IntoHostVal>::into_host_val((Ok(None),)).unwrap(),
            HostVal::OptStr(None)
        );
        assert_eq!(
            <(Result<Option<String>, String>,) as IntoHostVal>::into_host_val((Ok(Some(
                "v".into()
            )),))
            .unwrap(),
            HostVal::OptStr(Some("v".into()))
        );
    }

    /// The one table both doors read: every gated interface names a capability
    /// the host knows, `serves` answers by it, and the storage pair shares
    /// one flag.
    #[test]
    fn the_capability_table_is_the_one_both_doors_read() {
        use crate::skip_table::CAPABILITY_OF;
        // The rows are pinned as pairs, not only walked: a walk over the table
        // cannot notice a row that was deleted, nor one rewritten to name
        // another capability, because it declares whatever the row says. Every
        // one of these is a door that would otherwise open under the empty set
        // (MUT:capability-table-row-dropped).
        let mut rows: Vec<(&str, &str)> = CAPABILITY_OF.to_vec();
        rows.sort_unstable();
        assert_eq!(
            rows,
            [
                ("crypto", "random"),
                ("fetch-event", "fetch"),
                ("fetch-later-result", "fetch"),
                ("performance", "clock"),
                ("storage", "storage"),
                ("window-local-storage", "storage"),
            ]
        );
        for (interface, capability) in CAPABILITY_OF {
            assert!(matches!(
                *capability,
                "fetch" | "clock" | "random" | "storage"
            ));
            let mut declared = Capabilities::core_only();
            assert!(
                !declared.serves(interface),
                "{interface} must be withheld under the empty set"
            );
            match *capability {
                "fetch" => declared.fetch = true,
                "clock" => declared.clock = true,
                "random" => declared.random = true,
                "storage" => declared.storage = true,
                _ => unreachable!(),
            }
            assert!(
                declared.serves(interface),
                "{interface} must be served once declared"
            );
            // And by that capability alone: declaring every other flag this
            // type has, with the row's own left off, leaves the row withheld —
            // so an arm widened with an `||` is caught here however it is
            // widened (MUT:serves-arm-widened).
            let mut all_but_this = Capabilities {
                fetch: true,
                clock: true,
                random: true,
                stdio: true,
                env: true,
                storage: true,
                preopen: true,
            };
            match *capability {
                "fetch" => all_but_this.fetch = false,
                "clock" => all_but_this.clock = false,
                "random" => all_but_this.random = false,
                "storage" => all_but_this.storage = false,
                _ => unreachable!(),
            }
            assert!(
                !all_but_this.serves(interface),
                "{interface} must stay withheld when only its own capability is missing"
            );
        }
        // An interface the table does not name needs no capability.
        assert!(Capabilities::core_only().serves("document"));
        // And every gated one is withheld by name under the empty set: the
        // closure a deleted row would open.
        for interface in [
            "fetch-event",
            "fetch-later-result",
            "storage",
            "window-local-storage",
            "performance",
            "crypto",
        ] {
            assert!(
                !Capabilities::core_only().serves(interface),
                "{interface} must be withheld under the empty set"
            );
        }
        // Every interface on the script door is either one of the eight core
        // interfaces or a row of the table. A gated interface added to the
        // door without a row would resolve under the empty set, and the
        // loader calls it without asking `serves` again
        // (MUT:capability-table-row-dropped).
        let core = [
            "lifecycle",
            "document",
            "node",
            "element",
            "parent-node",
            "event-target",
            "non-element-parent-node",
            "css-style-declaration",
        ];
        let mut seen = std::collections::BTreeSet::new();
        for function in world_table() {
            seen.insert(function.interface);
        }
        for interface in seen {
            assert!(
                core.contains(&interface)
                    || CAPABILITY_OF.iter().any(|(name, _)| *name == interface),
                "{interface} is on the script door but is neither core nor gated",
            );
        }
    }
    /// The names must be unique on that side: a name listed twice still passes a
    /// set comparison, yet wasmtime refuses the second registration.
    fn assert_unique(names: &[(String, String)], side: &str) {
        let mut sorted = names.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            names.len(),
            "{side} lists a name twice: {names:?}"
        );
    }

    /// Every declared function is shielded from a second definition: the
    /// stub generator skips it by name, or leaves its whole interface
    /// alone. Every name it skips still names a declared function, and no
    /// name is listed twice on either side.
    #[test]
    fn every_declared_function_is_shielded_from_a_stub() {
        let mut skipped: Vec<(String, String)> = MANUAL_FUNCTIONS
            .iter()
            .flat_map(|(interface, functions)| {
                functions
                    .iter()
                    .map(move |name| ((*interface).to_owned(), (*name).to_owned()))
            })
            .collect();
        skipped.sort();
        let declared: Vec<(String, String)> = world_table()
            .map(|f| (f.interface.to_owned(), f.name.to_owned()))
            .collect();
        assert_unique(&skipped, "the stub generator's skip table");
        assert_unique(&declared, "the world_functions! declarations");
        let mut interfaces: Vec<(String, String)> = MANUAL_INTERFACES
            .iter()
            .map(|name| ((*name).to_owned(), String::new()))
            .collect();
        interfaces.sort();
        let listed = interfaces.len();
        interfaces.dedup();
        assert_eq!(
            listed,
            interfaces.len(),
            "the whole-interface skip list names an interface twice"
        );

        // An interface the generator stubs function by function declares exactly
        // what it skips; one it leaves alone declares what it likes.
        let mut partial: Vec<(String, String)> = declared
            .iter()
            .filter(|(interface, _)| !MANUAL_INTERFACES.contains(&interface.as_str()))
            .cloned()
            .collect();
        partial.sort();
        assert_eq!(partial, skipped);
    }

    /// `lifecycle.start` is declared like every other function: a script component
    /// moves the host machine to `Running` itself, and the second call is
    /// refused with the machine's own words. The declared body is the one the
    /// wasm door binds too, though the fixture never calls it there.
    #[test]
    fn the_declared_lifecycle_start_moves_the_machine() {
        let mut state = state();
        assert_eq!(state.lifecycle, LifecycleState::Idle);
        assert_eq!(
            call(&mut state, "lifecycle", "start", &[]).unwrap(),
            HostVal::Unit,
        );
        assert_eq!(state.lifecycle, LifecycleState::Running);
        let error = call(&mut state, "lifecycle", "start", &[]).unwrap_err();
        assert_eq!(
            error,
            "cannot move from Running to Running; the lifecycle has no such edge"
        );
    }

    /// The script door reaches the bodies the wasm door binds: for the same
    /// calls it hands out the same handles, leaves the same tree and paints
    /// the same pixels as the `HostDom` methods those bodies call.
    #[test]
    fn the_script_door_drives_the_same_dom_as_the_bodies() {
        let mut via_door = state();
        let body = some_u64(call(&mut via_door, "document", "get-body", &[]).unwrap());
        assert_eq!(body, crate::host::handles::BODY);

        let heading = u64_of(
            call(
                &mut via_door,
                "document",
                "create-element",
                &[HostVal::Str("h1".to_owned()), HostVal::OptStr(None)],
            )
            .unwrap(),
        );
        let text = u64_of(
            call(
                &mut via_door,
                "document",
                "create-text-node",
                &[HostVal::Str("hello".to_owned())],
            )
            .unwrap(),
        );
        call(
            &mut via_door,
            "node",
            "append-child",
            &[HostVal::U64(body), HostVal::U64(heading)],
        )
        .unwrap();
        call(
            &mut via_door,
            "node",
            "append-child",
            &[HostVal::U64(heading), HostVal::U64(text)],
        )
        .unwrap();
        call(
            &mut via_door,
            "element",
            "set-attribute",
            &[
                HostVal::U64(heading),
                HostVal::Str("id".to_owned()),
                HostVal::Str("title".to_owned()),
            ],
        )
        .unwrap();
        call(
            &mut via_door,
            "css-style-declaration",
            "set-property",
            &[
                HostVal::U64(heading),
                HostVal::Str("color".to_owned()),
                HostVal::Str("red".to_owned()),
                HostVal::OptStr(None),
            ],
        )
        .unwrap();
        call(
            &mut via_door,
            "node",
            "set-text-content",
            &[
                HostVal::U64(text),
                HostVal::OptStr(Some("hello".to_owned())),
            ],
        )
        .unwrap();

        let document = || HostVal::U64(crate::host::handles::DOCUMENT);
        assert_eq!(
            call(
                &mut via_door,
                "non-element-parent-node",
                "get-element-by-id",
                &[document(), HostVal::Str("title".to_owned())],
            )
            .unwrap(),
            HostVal::OptU64(Some(heading))
        );
        assert_eq!(
            call(
                &mut via_door,
                "parent-node",
                "query-selector",
                &[document(), HostVal::Str("#title".to_owned())],
            )
            .unwrap(),
            HostVal::OptU64(Some(heading))
        );
        assert_eq!(
            call(
                &mut via_door,
                "parent-node",
                "query-selector",
                &[document(), HostVal::Str("h1".to_owned())],
            )
            .unwrap(),
            HostVal::OptU64(Some(heading))
        );
        assert_eq!(
            call(
                &mut via_door,
                "node",
                "get-text-content",
                &[HostVal::U64(heading)],
            )
            .unwrap(),
            HostVal::OptStr(Some("hello".to_owned()))
        );
        let listener = call(
            &mut via_door,
            "event-target",
            "add-event-listener",
            &[
                HostVal::U64(heading),
                HostVal::Str("click".to_owned()),
                HostVal::Bool(false),
            ],
        )
        .unwrap();
        assert_eq!(listener, HostVal::U64(1));
        assert_eq!(via_door.listeners.len(), 1);
        call(
            &mut via_door,
            "event-target",
            "remove-event-listener",
            &[HostVal::U64(heading), HostVal::U64(1)],
        )
        .unwrap();
        assert_eq!(via_door.listeners.len(), 0);
        call(
            &mut via_door,
            "event-target",
            "prevent-default",
            &[HostVal::U64(1)],
        )
        .unwrap();

        // A propagation is cancelled by the call that runs inside it, and by
        // nothing else: the same body the wasm door binds.
        via_door.dispatching_propagation = Some(7);
        call(
            &mut via_door,
            "event-target",
            "stop-propagation",
            &[HostVal::U64(1)],
        )
        .unwrap();
        assert!(via_door.cancelled_propagations.contains(&7));
        via_door.dispatching_propagation = None;
        call(
            &mut via_door,
            "event-target",
            "stop-propagation",
            &[HostVal::U64(1)],
        )
        .unwrap();
        assert_eq!(via_door.cancelled_propagations.len(), 1);

        // The same tree, built through the methods the bodies call.
        let mut oracle = state();
        let oracle_heading = oracle.dom.create_element("h1");
        let oracle_text = oracle.dom.create_text_node("hello");
        oracle.dom.append_child(body, oracle_heading);
        oracle.dom.append_child(oracle_heading, oracle_text);
        oracle.dom.set_attribute(oracle_heading, "id", "title");
        oracle
            .dom
            .set_style_property(oracle_heading, "color", "red");
        oracle.dom.set_text_content(oracle_text, "hello");

        assert_eq!((heading, text), (oracle_heading, oracle_text));
        assert_eq!(via_door.dom.handles.len(), oracle.dom.handles.len());
        assert_eq!(via_door.dom.node_count(), oracle.dom.node_count());
        assert_eq!(via_door.dom.next_handle, oracle.dom.next_handle);

        let config = aris_render::RenderConfig {
            width: 64,
            height: 64,
            scale: 1.0,
        };
        let painted = crate::host::render_to_frame(&mut via_door.dom, &config).unwrap();
        let expected = crate::host::render_to_frame(&mut oracle.dom, &config).unwrap();
        assert_eq!(painted.rgba, expected.rgba);

        // …and the page is not the empty seed.
        let mut seed = state();
        let blank = crate::host::render_to_frame(&mut seed.dom, &config).unwrap();
        assert_ne!(painted.rgba, blank.rgba);
    }

    #[test]
    fn the_script_door_checks_arity_and_argument_types() {
        let mut state = state();
        let error = call(&mut state, "document", "create-element", &[]).unwrap_err();
        assert_eq!(error, "document.create-element takes 2 argument(s), got 0");
        let error = call(
            &mut state,
            "document",
            "create-element",
            &[HostVal::U64(7), HostVal::OptStr(None)],
        )
        .unwrap_err();
        assert_eq!(error, "expected a string, got 7n");
        assert_eq!(
            world_function("document", "create-element").unwrap().params,
            2
        );
        assert_eq!(world_function("document", "get-body").unwrap().params, 0);
        // An unknown child is not appended and comes back as it went in.
        let handles = [HostVal::U64(crate::host::handles::BODY), HostVal::U64(999)];
        assert_eq!(
            call(&mut state, "node", "append-child", &handles).unwrap(),
            HostVal::U64(999)
        );
    }

    #[test]
    fn a_function_the_host_does_not_implement_is_absent() {
        assert!(world_function("document", "no-such-function").is_none());
        assert!(world_function("no-such-interface", "create-element").is_none());
    }

    #[test]
    fn a_wit_level_error_travels_as_the_call_error() {
        let refused: (Result<(), String>,) = (Err("refused".to_owned()),);
        assert_eq!(refused.into_host_val().unwrap_err(), "refused");
        let accepted: (Result<(), String>,) = (Ok(()),);
        assert_eq!(accepted.into_host_val().unwrap(), HostVal::Unit);
        assert_eq!(
            <u64 as FromHostVal>::from_host_val(&HostVal::OptU64(Some(3))),
            Err("expected a bigint handle, got 3n".to_owned())
        );
        // An absent value reads as the script spells it, not as a Rust variant.
        assert_eq!(
            <u64 as FromHostVal>::from_host_val(&HostVal::None),
            Err("expected a bigint handle, got undefined".to_owned())
        );
        assert_eq!(
            <String as FromHostVal>::from_host_val(&HostVal::OptStr(None)),
            Err("expected a string, got undefined".to_owned())
        );
    }
}
