(component
  (type $set_timeout_ty (func (param "callback-id" u64) (param "ms" s32) (result s32)))
  (import "tairitsu-browser:full/platform-helpers@0.2.0" (instance $ph
    (export "set-timeout" (func (type $set_timeout_ty)))
  ))
  (core module $m
    (type $it (func (param i64 i32) (result i32)))
    (import "ph" "set-timeout" (func $set_timeout (type $it)))
    (global $ran (mut i32) (i32.const 0))
    (func $on_timeout (param i64)
      (global.set $ran (i32.add (global.get $ran) (i32.const 1))))
    (func $run
      (call $set_timeout (i64.const 42) (i32.const 0))
      (drop))
    (export "on_timeout" (func $on_timeout))
    (export "run" (func $run))
    (func (export "get_ran") (result i32) (global.get $ran))
  )
  (alias export $ph "set-timeout" (func $set_timeout_import))
  (core func $ph_set_timeout (canon lower (func $set_timeout_import)))
  (core instance $i (instantiate $m
    (with "ph" (instance (export "set-timeout" (func $ph_set_timeout))))))
  (core instance $gi (instantiate $m
    (with "ph" (instance (export "set-timeout" (func $ph_set_timeout))))))
  (alias core export $gi "run" (core func $run_cf))
  (func (export "run") (canon lift (core func $run_cf)))
  (alias core export $gi "on_timeout" (core func $on_timeout))
  (alias core export $gi "get_ran" (core func $get_ran))
  (type $cb (func (param "callback-id" u64)))
  (type $get_ran_ty (func (result s32)))
  (func (export "on-timeout") (type $cb) (canon lift (core func $on_timeout)))
  (func (export "get-ran") (type $get_ran_ty) (canon lift (core func $get_ran)))
)
