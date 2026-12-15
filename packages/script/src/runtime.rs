//! The runtime a host drives: load an entry module, call its exports.

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::fmt;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use aris_host::HostDomState;
use boa_engine::builtins::promise::PromiseState;
use boa_engine::job::{Job, JobExecutor, SimpleJobExecutor};
use boa_engine::object::JsObject;
use boa_engine::object::builtins::JsPromise;
use boa_engine::property::Attribute;
use boa_engine::vm::RuntimeLimits;
use boa_engine::{
    Context, JsError, JsResult, JsString, JsValue, Module, NativeFunction, Source, js_string,
};

use crate::loader::WorldLoader;

/// The host state as the context holds it, with the clock of the running
/// scope. `Context::insert_data` takes any type; the newtype keeps
/// `Rc<RefCell<..>>` from standing for something else.
pub(crate) struct HostState(pub(crate) Rc<RefCell<HostDomState>>, pub(crate) Rc<Clock>);

/// The export the entry module gives the host to call first. The wasm door
/// knows it as the exported `lifecycle.start`.
pub const START_EXPORT: &str = "onStart";

/// What one load or one export call may cost. A budget is always present;
/// an embedder loosens it explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptLimits {
    /// Loop iterations one function call may run before the engine throws.
    /// The engine counts per call, so nested calls each get this budget.
    /// `u64::MAX` is the engine's own no-limit: it brings back a loop that
    /// never returns, and the deadline does not catch it, because a loop
    /// calls no host function and queues no job.
    pub loop_iteration: u64,
    /// Function calls one thread of execution may nest before the engine
    /// throws.
    pub recursion: usize,
    /// Wall-clock budget for one load or one export call, checked when the
    /// script calls a host function, when it queues a job, and while a scope
    /// waits for a promise. A promise nothing can settle reaches it too.
    ///
    /// It is **not** a bound on compute. The engine has no interrupt hook, so
    /// work that neither calls a host function nor queues a job runs to
    /// completion first: a loop inside a built-in (`Array.from` over a huge
    /// length), or recursion whose frames each get their own iteration
    /// budget. A single loop in one frame stops at `loop_iteration`; work
    /// spread over many frames does not. Bounding that needs the runtime on
    /// its own thread with a hard timeout; the engine's context is not `Send`.
    ///
    /// A deadline too far ahead for the clock to represent never expires;
    /// `Duration::MAX` is that.
    pub deadline: Duration,
}

/// The deadline `ScriptLimits::default()` runs under. A constant, so that the
/// implementation, its doc and the test that pins it read one number.
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(5);

impl Default for ScriptLimits {
    /// One million iterations per call, the engine's own recursion limit of
    /// 512, and `DEFAULT_DEADLINE` per call.
    fn default() -> Self {
        Self {
            loop_iteration: 1_000_000,
            recursion: 512,
            deadline: DEFAULT_DEADLINE,
        }
    }
}

/// The deadline of the running scope, and whether anything refused because
/// it had passed.
#[derive(Debug, Default)]
pub(crate) struct Clock {
    deadline: Cell<Option<Instant>>,
    pub(crate) refused: Cell<bool>,
}

impl Clock {
    /// True once the running scope's deadline has passed.
    pub(crate) fn expired(&self) -> bool {
        self.deadline
            .get()
            .is_some_and(|deadline| Instant::now() >= deadline)
    }
}

/// The engine's own queues behind the clock: a job offered after the
/// deadline is dropped instead of queued, so a storm of microtasks ends with
/// the drain instead of running until the host dies.
struct BoundedJobs {
    inner: Rc<SimpleJobExecutor>,
    clock: Rc<Clock>,
}

impl JobExecutor for BoundedJobs {
    fn enqueue_job(self: Rc<Self>, job: Job, context: &mut Context) {
        if self.clock.expired() {
            self.clock.refused.set(true);
            return;
        }
        self.inner.clone().enqueue_job(job, context);
    }

    fn run_jobs(self: Rc<Self>, context: &mut Context) -> JsResult<()> {
        self.inner.clone().run_jobs(context)
    }
}

/// Why the script door refused.
#[derive(Debug)]
pub enum ScriptError {
    /// The engine refused: a parse, link or evaluation error, a rejected
    /// promise, a limit.
    Engine(JsError),
    /// A load or a call outlived its wall-clock budget (`ScriptLimits::deadline`):
    /// a host function refused, a job was dropped, or a promise nothing can
    /// settle ran out the wait.
    Deadline,
    /// No entry module is loaded, or it does not export the name called.
    MissingExport(String),
    /// The export by that name is not a function.
    NotAFunction(String),
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScriptError::Engine(error) => write!(f, "script: {error}"),
            ScriptError::Deadline => write!(f, "script: the load or call outlived its deadline"),
            ScriptError::MissingExport(name) => {
                write!(f, "script: the entry module does not export `{name}`")
            }
            ScriptError::NotAFunction(name) => {
                write!(f, "script: the entry module's `{name}` is not a function")
            }
        }
    }
}

impl std::error::Error for ScriptError {}

/// A JS context over one host state, with the world's interfaces importable.
pub struct ScriptRuntime {
    context: Context,
    host: Rc<RefCell<HostDomState>>,
    clock: Rc<Clock>,
    limits: ScriptLimits,
    entry: Option<Module>,
}

impl ScriptRuntime {
    /// A runtime over `state` under the default limits.
    pub fn new(state: HostDomState) -> JsResult<Self> {
        Self::with_limits(state, ScriptLimits::default())
    }

    /// A runtime over `state` under `limits`.
    pub fn with_limits(state: HostDomState, limits: ScriptLimits) -> JsResult<Self> {
        let host = Rc::new(RefCell::new(state));
        let clock = Rc::new(Clock::default());
        let jobs = Rc::new(BoundedJobs {
            inner: Rc::new(SimpleJobExecutor::new()),
            clock: clock.clone(),
        });
        // The loader carries the capability set: it answers at resolution,
        // where the wasm door answers at instantiation.
        let capabilities = host.borrow().capabilities;
        let loader = WorldLoader::new(capabilities);
        let mut context = Context::builder()
            .module_loader(Rc::new(loader))
            .job_executor(jobs)
            .build()?;
        apply_engine_limits(&mut context, &limits);
        context.insert_data(HostState(host.clone(), clock.clone()));
        install_console(&mut context)?;
        Ok(Self {
            context,
            host,
            clock,
            limits,
            entry: None,
        })
    }

    /// The limits this runtime runs under.
    pub fn limits(&self) -> ScriptLimits {
        self.limits
    }

    /// Run under `limits` from the next call on. The iteration and recursion
    /// limits reach the engine at once; the deadline is read when a scope opens.
    pub fn set_limits(&mut self, limits: ScriptLimits) {
        apply_engine_limits(&mut self.context, &limits);
        self.limits = limits;
    }

    /// Run `work` under one deadline. A host function the script calls, or a job
    /// it queues, after the deadline refuses and the scope reports `Deadline`
    /// whatever else the work returned.
    fn within_deadline<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> Result<T, ScriptError> {
        self.clock.refused.set(false);
        self.clock
            .deadline
            .set(Instant::now().checked_add(self.limits.deadline));
        let outcome = work(self);
        self.clock.deadline.set(None);
        if self.clock.refused.get() {
            Err(ScriptError::Deadline)
        } else {
            Ok(outcome)
        }
    }

    /// Parse, link and evaluate `source` as the component's entry module. A
    /// failed load leaves no entry module behind.
    pub fn load(&mut self, source: &str, name: &str) -> Result<(), ScriptError> {
        self.entry = None;
        // The module is installed only once the scope confirms that nothing
        // refused: a load that ran out of its budget leaves no entry behind,
        // whatever the module managed to evaluate before it did.
        let module = self.within_deadline(|runtime| runtime.load_module(source, name))??;
        self.entry = Some(module);
        Ok(())
    }

    fn load_module(&mut self, source: &str, name: &str) -> Result<Module, ScriptError> {
        let parse = Source::from_bytes(source.as_bytes()).with_path(Path::new(name));
        let module = Module::parse(parse, None, &mut self.context).map_err(ScriptError::Engine)?;
        let settled = module.load_link_evaluate(&mut self.context);
        self.settle(&settled)?;
        self.context.run_jobs().map_err(ScriptError::Engine)?;
        Ok(module)
    }

    /// Call the entry module's export `name`: `Ok(None)` when nothing by that
    /// name is exported or it is not a function. The jobs the call queues
    /// (promise callbacks, dynamic imports) run before it returns. The wasm
    /// door has no job queue: its guests resume through the timer and event
    /// pumps, so this drain is the script door's own.
    pub fn call_export(
        &mut self,
        name: &str,
        args: &[JsValue],
    ) -> Result<Option<JsValue>, ScriptError> {
        self.within_deadline(|runtime| runtime.call(name, args))?
    }

    fn call(&mut self, name: &str, args: &[JsValue]) -> Result<Option<JsValue>, ScriptError> {
        let export = self.export_value(name)?;
        let Some(function) = export.as_ref().and_then(JsValue::as_function) else {
            return Ok(None);
        };
        let returned = function
            .call(&JsValue::undefined(), args, &mut self.context)
            .map_err(ScriptError::Engine)?;
        // A function that returned a promise has not finished: settle it here,
        // so an async export reports its rejection like a sync one.
        let returned = match returned.as_promise() {
            Some(promise) => self.settle(&promise)?,
            None => returned,
        };
        self.context.run_jobs().map_err(ScriptError::Engine)?;
        Ok(Some(returned))
    }

    /// Wait for `promise` to settle under the running scope's deadline: the
    /// jobs it needs run here, and a promise nothing can settle reaches the
    /// deadline instead of spinning on the CPU. A rejection is the error of
    /// the call that waited.
    ///
    /// The engine's `await_blocking` is the same loop without the clock, so a
    /// promise nothing can settle would spin there for ever.
    fn settle(&mut self, promise: &JsPromise) -> Result<JsValue, ScriptError> {
        loop {
            match promise.state() {
                PromiseState::Fulfilled(value) => return Ok(value),
                PromiseState::Rejected(reason) => {
                    return Err(ScriptError::Engine(JsError::from_opaque(reason)));
                }
                PromiseState::Pending => {
                    if self.clock.expired() {
                        self.clock.refused.set(true);
                        return Err(ScriptError::Deadline);
                    }
                    self.context.run_jobs().map_err(ScriptError::Engine)?;
                    if matches!(promise.state(), PromiseState::Pending) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
        }
    }

    /// The entry module's export `name`, `None` when the module does not
    /// export that name at all. An export whose value is `undefined` is a value:
    /// it is what the module said, and `None` would report a name that is
    /// there as one that is not.
    pub fn export_value(&mut self, name: &str) -> Result<Option<JsValue>, ScriptError> {
        let entry = self
            .entry
            .as_ref()
            .ok_or_else(|| ScriptError::MissingExport(name.to_owned()))?;
        let key = JsString::from(name);
        // The namespace holds every export, including the ones whose value is
        // `undefined`, so a name is missing only when it is not in there.
        let namespace = entry.namespace(&mut self.context);
        let exported = namespace
            .has_property(key.clone(), &mut self.context)
            .map_err(ScriptError::Engine)?;
        if !exported {
            return Ok(None);
        }
        let value = entry
            .get_value(key, &mut self.context)
            .map_err(ScriptError::Engine)?;
        Ok(Some(value))
    }

    /// Call the export the wasm door knows as `lifecycle.start`. The component
    /// moves the host machine to `Running` itself, by calling the `start` it imports
    /// from `@celestia-island/tairitsu-world/lifecycle`. `aris_app` does it for a wasm
    /// guest after the guest's export returns, because the fixture never calls the
    /// `start` it stands for. A script component has no such host, and needs none: it
    /// calls the `start` it imports from inside `onStart`, which is what this method
    /// runs.
    pub fn start(&mut self) -> Result<(), ScriptError> {
        let Some(export) = self.export_value(START_EXPORT)? else {
            return Err(ScriptError::MissingExport(START_EXPORT.to_owned()));
        };
        if export.as_function().is_none() {
            return Err(ScriptError::NotAFunction(START_EXPORT.to_owned()));
        }
        self.call_export(START_EXPORT, &[])?;
        Ok(())
    }

    /// Read the host state. The guard borrows the runtime, so the borrow
    /// checker already refuses a call into the script while it is held.
    pub fn state(&self) -> Ref<'_, HostDomState> {
        self.host.borrow()
    }

    /// Change the host state. The guard borrows the runtime, so the borrow
    /// checker already refuses a call into the script while it is held.
    pub fn state_mut(&self) -> RefMut<'_, HostDomState> {
        self.host.borrow_mut()
    }
}

/// Put the iteration and recursion limits to the engine. The deadline is the
/// runtime's own: the engine has no clock.
fn apply_engine_limits(context: &mut Context, limits: &ScriptLimits) {
    let engine: &mut RuntimeLimits = context.runtime_limits_mut();
    engine.set_loop_iteration_limit(limits.loop_iteration);
    engine.set_recursion_limit(limits.recursion);
}

/// `console` with the four levels that write a line. It is the one
/// addition to the ECMAScript built-ins: a server-style environment has it,
/// a browser's `window` it does not have. A line is written only when
/// `ARIS_SCRIPT_CONSOLE` is set in the environment: the script door's own switch,
/// of the same kind as the wasm door's call trace (`ARIS_HOST_CALLS`), and a different
/// variable, so one can be on without the other. An embedder that wants the
/// output sets it. There is no sink to route: a component's console is a
/// debugging aid, not a channel to the host.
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
            if std::env::var_os("ARIS_SCRIPT_CONSOLE").is_some() {
                eprintln!("[script {level}] {line}");
            }
            Ok(JsValue::undefined())
        })
        .to_js_function(context.realm());
        console.set(js_string!(name), JsValue::from(function), false, context)?;
    }
    context.register_global_property(js_string!("console"), console, Attribute::all())
}
