fn main() { emit_autocfg(); }

/// Add configuration that depends on rust version
fn emit_autocfg() {
    const PROBE_BOX: &str = r#" || {
        let s = "foo".to_owned();
        let _b: Box<[String]> = [s].as_slice().into();
    }
    "#;

    let ac = autocfg::new();

    // check if we have `Box<[T]>: From<&[T: Clone]>` loosened from `T: Copy` (1.71)
    ac.emit_expression_cfg(PROBE_BOX, "box_from_slice_has_clone_bound");
    println!("cargo:rustc-check-cfg=cfg(box_from_slice_has_clone_bound)");
}
