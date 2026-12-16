//! The module loader that resolves the world's interfaces in memory.

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;

use aris_host::HostVal;
use aris_host::host::{world_function, world_table};
use boa_engine::module::{ModuleLoader, ModuleRequest, Referrer};
use boa_engine::{
    Context, IntoJsModule, JsNativeError, JsResult, JsString, JsValue, Module, NativeFunction,
};

use crate::runtime::HostState;
use crate::value::{from_js, to_js};

/// Every import of a world interface starts with this; what follows is the
/// interface's WIT name.
pub const WORLD_PREFIX: &str = "@celestia-island/tairitsu-world/";

/// Resolves `@celestia-island/tairitsu-world/<interface>` to the functions the host
/// declares for that interface, one module per specifier.
///
/// The capability check lives here, at resolution, because that is where the
/// wasm door checks it too: a guest that does not declare `storage` never
/// gets the instance registered and fails instantiation. Here it never gets
/// a module, so nothing downstream can call the interface — the failure lands
/// before the guest's own code runs, not on the first call.
pub(crate) struct WorldLoader {
    modules: RefCell<HashMap<String, Module>>,
    capabilities: aris_host::Capabilities,
}

impl WorldLoader {
    /// A loader over the capabilities `state` was built with.
    pub(crate) fn new(capabilities: aris_host::Capabilities) -> Self {
        Self {
            modules: RefCell::new(HashMap::new()),
            capabilities,
        }
    }

    fn load(&self, request: &ModuleRequest, context: &RefCell<&mut Context>) -> JsResult<Module> {
        let specifier = request.specifier().to_std_string_escaped();
        if let Some(module) = self.modules.borrow().get(&specifier) {
            return Ok(module.clone());
        }
        let interface = specifier.strip_prefix(WORLD_PREFIX).ok_or_else(|| {
            JsNativeError::typ().with_message(format!(
                "only `{WORLD_PREFIX}<interface>` imports resolve here, not `{specifier}`"
            ))
        })?;
        // The capability gate, at resolution: an interface the host does not
        // serve never becomes a module. The guest cannot call what it cannot
        // import, so an undeclared capability is a load error naming the
        // interface — the script door's answer to the wasm door's unknown
        // import at instantiation.
        if !self.capabilities.serves(interface) {
            return Err(JsNativeError::typ()
                .with_message(format!(
                    "this host serves no `{interface}` interface: the app declares no capability for it"
                ))
                .into());
        }
        let exports: Vec<(JsString, NativeFunction)> = world_table()
            .filter(|function| function.interface == interface)
            .map(|function| {
                (
                    export_name(function.name),
                    NativeFunction::from_copy_closure(move |_this, args, context| {
                        call_world(function, args, context)
                    }),
                )
            })
            .collect();
        if exports.is_empty() {
            return Err(JsNativeError::typ()
                .with_message(format!(
                    "this host declares no function of the `{interface}` interface"
                ))
                .into());
        }
        let module = exports.into_js_module(&mut context.borrow_mut());
        self.modules.borrow_mut().insert(specifier, module.clone());
        Ok(module)
    }
}

impl ModuleLoader for WorldLoader {
    fn load_imported_module(
        self: Rc<Self>,
        _referrer: Referrer,
        request: ModuleRequest,
        context: &RefCell<&mut Context>,
    ) -> impl Future<Output = JsResult<Module>> {
        std::future::ready(self.load(&request, context))
    }
}

/// The WIT name `create-element` as the script guest spells it: `createElement`.
fn export_name(wit: &str) -> JsString {
    let mut name = String::with_capacity(wit.len());
    let mut upper = false;
    for c in wit.chars() {
        if c == '-' {
            upper = true;
        } else if upper {
            name.extend(c.to_uppercase());
            upper = false;
        } else {
            name.push(c);
        }
    }
    JsString::from(name.as_str())
}

/// One declared function, called through the script door: the arguments are
/// read, the body runs on the host state, the result is offered back. Every
/// failure — a refused argument, a wrong count, a WIT-level error — is thrown.
fn call_world(
    function: &aris_host::WorldFn,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    debug_assert!(world_function(function.interface, function.name).is_some());
    let host = context
        .get_data::<HostState>()
        .expect("the runtime installs the host state");
    if host.1.expired() {
        host.1.refused.set(true);
        return Err(JsNativeError::error()
            .with_message("the call outlived its deadline")
            .into());
    }
    let arguments = args
        .iter()
        .map(from_js)
        .collect::<JsResult<Vec<HostVal>>>()?;
    let outcome = (function.call)(&mut host.0.borrow_mut(), &arguments);
    outcome
        .map(to_js)
        .map_err(|message| JsNativeError::error().with_message(message).into())
}
