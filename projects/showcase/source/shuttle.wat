(module
  (import "zeph_v1" "actor_count" (func $actor_count (result i32)))
  (import "zeph_v1" "actor_at" (func $actor_at (param i32) (result i32)))
  (import "zeph_v1" "move_actor" (func $move_actor (param i32 f32 f32 f32)))

  (func (export "abi_version") (result i32)
    i32.const 1)

  (func (export "update") (param $tick i64)
    (local $i i32) (local $count i32) (local $phase i32)
    (local.set $count (call $actor_count))
    (block $done
      (loop $actors
        (br_if $done (i32.ge_u (local.get $i) (local.get $count)))
        (local.set $phase
          (i32.rem_u
            (i32.add
              (i32.wrap_i64 (i64.rem_u (local.get $tick) (i64.const 120)))
              (i32.mul (local.get $i) (i32.const 30)))
            (i32.const 120)))
        (call $move_actor
          (call $actor_at (local.get $i))
          (f32.mul (f32.sub
            (f32.convert_i32_u
              (if (result i32) (i32.lt_u (local.get $phase) (i32.const 60))
                (then (local.get $phase))
                (else (i32.sub (i32.const 120) (local.get $phase)))))
            (f32.const 30))
            (f32.const 0.0625))
          (f32.const 0.375)
          (f32.mul
            (f32.sub (f32.convert_i32_u (local.get $i)) (f32.const 1))
            (f32.const 0.875)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $actors)))))
