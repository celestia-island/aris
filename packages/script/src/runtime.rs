//! The runtime a host drives: load an entry module, call its exports.

use std::cell::{Ref, RefCell, RefMut};
use std::fmt;
use std::path::Path;
use std::rc::Rc;

use aris_host::HostDomState;
use boa_engine::builtins::promise::PromiseState;
use boa_engine::object::JsObject;
use boa_engine::property::Attribute;
use boa_engine::{
    Context, JsError, JsResult, JsString, JsValue, Module, NativeFunction, Source, js_string,
};

use crate::loader::WorldLoader;

/// The host state as the context holds it. `Context::insert_data` takes any type;
/// the newtype keeps `Rc<RefCell<..>>` from standing for something else.
pub(crate) struct HostState(pub(crate) Rc<RefCell<HostDomState>>);

/// The entry module's export the host calls first: `lifecycle.start` on the wasm door.
pub const START_EXPORT: &str = "onStart";

/// Why the script door refused.
#[derive(Debug)]
pub enum ScriptError {
    /// The engine refused: a parse, link or evaluation error.
    Engine(JsError),
    /// The entry module has not finished evaluating: top-level await is not
    /// supported.
    Pending,
    /// No entry module is loaded, or it does not export the function called.
    MissingExport(String),
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScriptError::Engine(error) => write!(f, "script: {error}"),
            ScriptError::Pending => write!(f, "script: the entry module is still running"),
            ScriptError::MissingExport(name) => {
                write!(f, "script: the entry module does not export `{name}`")
            }
        }
    }
}

impl std::error::Error for ScriptError {}

/// A JS context over one host state, with the world's interfaces importable.
pub struct ScriptRuntime {
    context: Context,
    host: Rc<RefCell<HostDomState>>,
    entry: Option<Module>,
}

impl ScriptRuntime {
    pub fn new(state: HostDomState) -> JsResult<Self> {
        let host = Rc::new(RefCell::new(state));
        let mut context = Context::builder()
            .module_loader(Rc::new(WorldLoader::default()))
            .build()?;
        context.insert_data(HostState(host.clone()));
        install_console(&mut context)?;
        Ok(Self {
            context,
            host,
            entry: None,
        })
    }

    /// Parse, link and evaluate `source` as the component's entry module.
    /// A failed load leaves no entry module behind.
    pub fn load(&mut self, source: &str, name: &str) -> Result<(), ScriptError> {
        self.entry = None;
        let parse = Source::from_bytes(source.as_bytes()).with_path(Path::new(name));
        let module = Module::parse(parse, None, &mut self.context).map_err(ScriptError::Engine)?;
        let settled = module.load_link_evaluate(&mut self.context);
        self.context.run_jobs().map_err(ScriptError::Engine)?;
        match settled.state() {
            PromiseState::Fulfilled(_) => {}
            PromiseState::Rejected(reason) => {
                return Err(ScriptError::Engine(JsError::from_opaque(reason)));
            }
            PromiseState::Pending => return Err(ScriptError::Pending),
        }
        self.entry = Some(module);
        Ok(())
    }

    /// Call the entry module's export `name`: `Ok(None)` when nothing by that
    /// name is exported or it is not a function. The jobs the call queued
    /// (promise callbacks, dynamic imports) run before it returns, as the
    /// main loop drains after each export call on the wasm door.
    pub fn call_export(
        &mut self,
        name: &str,
        args: &[JsValue],
    ) -> Result<Option<JsValue>, ScriptError> {
        let export = self.export_value(name)?;
        let Some(function) = export.as_ref().and_then(JsValue::as_function) else {
            return Ok(None);
        };
        let result = function
            .call(&JsValue::undefined(), args, &mut self.context)
            .map_err(ScriptError::Engine);
        self.context.run_jobs().map_err(ScriptError::Engine)?;
        result.map(Some)
    }

    /// The entry module's export `name`, `None` when there is none.
    pub fn export_value(&mut self, name: &str) -> Result<Option<JsValue>, ScriptError> {
        let entry = self
            .entry
            .as_ref()
            .ok_or_else(|| ScriptError::MissingExport(name.to_owned()))?;
        let value = entry
            .get_value(JsString::from(name), &mut self.context)
            .map_err(ScriptError::Engine)?;
        Ok((!value.is_undefined()).then_some(value))
    }

    /// Call the export the wasm door knows as `lifecycle.start`.
    pub fn start(&mut self) -> Result<(), ScriptError> {
        match self.call_export(START_EXPORT, &[])? {
            Some(_) => Ok(()),
            None => Err(ScriptError::MissingExport(START_EXPORT.to_owned())),
        }
    }

    /// Read the host state. Drop the guard before calling into the script: a
    /// host function borrows the state too.
    pub fn state(&self) -> Ref<'_, HostDomState> {
        self.host.borrow()
    }

    /// Change the host state. Drop the guard before calling into the script: a
    /// host function borrows the state too.
    pub fn state_mut(&self) -> RefMut<'_, HostDomState> {
        self.host.borrow_mut()
    }
}

/// `console` with the four levels that write a line. It is the one
/// addition to the ECMAScript built-ins: a server-style environment has it,
/// a browser's `window` it does not have.
fn install_console(context: &mut Context) -> JsResult<()> {
    const LEVELS: [(&str, &str); 4] = [
        ("log", "log"),
        ("info", "info"),
        ("warn", "warning"),
        ("error", "error"),
    ];
    let console = JsObject::with_object_proto(context.intrinsics());
    for (name, level) in LEVELS {
        let function = NativeFunction::from_copy_closure(move |_this, args, _context| {
            let line = args
                .iter()
                .map(|argument| argument.display().to_string())
                .collect::<Vec<_>>()
                .join(" ");
            eprintln!("[script {level}] {line}");
            Ok(JsValue::undefined())
        })
        .to_js_function(context.realm());
        console.set(js_string!(name), JsValue::from(function), false, context)?;
    }
    context.register_global_property(js_string!("console"), console, Attribute::all())
}
