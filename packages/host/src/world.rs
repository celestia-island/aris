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
//! The declaration lists what the host implements. Everything else in the world
//! is a generated stub on the wasm door (`stubs.rs`) and absent from the table.

use crate::host::HostDomState;

/// A value crossing the script door.
#[derive(Debug, Clone, PartialEq)]
pub enum HostVal {
    /// No value (a function without a result).
    Unit,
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
    format!("expected {wanted}, got {got:?}")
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
            HostVal::OptStr(None) | HostVal::OptU64(None) => Ok(None),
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
            other => Err(mismatch("a u64", other)),
        }
    }
}

impl FromHostVal for bool {
    fn from_host_val(value: &HostVal) -> Result<Self, String> {
        match value {
            HostVal::Bool(flag) => Ok(*flag),
            other => Err(mismatch("a bool", other)),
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
    use crate::host::{Capabilities, HostDomState, world_function, world_table};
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

    /// The quoted names of one region of the stub generator's skip table, in
    /// order: a name that follows an opening parenthesis starts an interface,
    /// every other one is a function of the interface started last.
    fn skipped_names(region: &str) -> Vec<(String, String)> {
        let mut names = Vec::new();
        let mut interface = String::new();
        let mut previous = '\0';
        let mut chars = region.chars();
        while let Some(c) = chars.next() {
            if c != '"' {
                if !c.is_whitespace() {
                    previous = c;
                }
                continue;
            }
            let quoted: String = chars.by_ref().take_while(|c| *c != '"').collect();
            chars.next();
            if previous == '(' {
                interface = quoted;
            } else {
                names.push((interface.clone(), quoted));
            }
            previous = '"';
        }
        names
    }

    #[test]
    fn skipped_names_reads_the_shape_of_the_skip_table() {
        assert_eq!(
            skipped_names("= [(\n \"a\", [\"x\", \"y\"]), (\"b\", [\"z\"])].into_iter()"),
            vec![
                ("a".to_owned(), "x".to_owned()),
                ("a".to_owned(), "y".to_owned()),
                ("b".to_owned(), "z".to_owned()),
            ]
        );
    }

    /// The names the stub generator skips must be exactly the names declared
    /// here: a name missing from that list gets a stub as well, and wasmtime
    /// refuses the second definition of one import.
    #[test]
    fn declared_functions_are_exactly_the_stub_generator_skip_list() {
        let build_script = include_str!("../build.rs");
        let region = build_script
            .split("let manual_functions")
            .nth(1)
            .and_then(|rest| rest.split("let capability_of").next())
            .expect("build.rs has a manual_functions table before capability_of");
        let mut skipped = skipped_names(region);
        skipped.sort();

        let mut declared: Vec<(String, String)> = world_table()
            .map(|f| (f.interface.to_owned(), f.name.to_owned()))
            .collect();
        declared.sort();
        declared.dedup();

        assert_eq!(declared, skipped);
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
        assert_eq!(error, "expected a string, got U64(7)");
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
            Err("expected a u64, got OptU64(Some(3))".to_owned())
        );
    }
}
