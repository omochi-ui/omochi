(component
  (core module $guest
    (memory (export "memory") 1)
    ;; Packing must type-check the component without executing this start function.
    (func $start unreachable)
    (start $start)
    (func (export "realloc") (param i32 i32 i32 i32) (result i32) unreachable)
    (func (export "initialize") (result i32) unreachable)
    (func (export "action") (param i32 i32) (result i32) unreachable))
  (core instance $instance (instantiate $guest))
  (type $messages (result (list string) (error string)))
  (func $initialize (result $messages)
    (canon lift (core func $instance "initialize") (memory (core memory $instance "memory"))))
  (func $action (param "message" string) (result $messages)
    (canon lift (core func $instance "action") (memory (core memory $instance "memory"))
                (realloc (core func $instance "realloc"))))
  (export "initialize" (func $initialize))
  (export "action" (func $action)))
