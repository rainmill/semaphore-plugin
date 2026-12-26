//! Every screen this plugin declares reads as a resource: a slip in a
//! descriptor is found here, before an application starts with it.

#[test]
fn every_descriptor_reads_as_a_resource() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("descriptors");
    let mut read = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        let name = path.display().to_string();
        if let Err(e) = laterite_admin::descriptor::from_yaml(&text, &name) {
            panic!("{name}: {e}");
        }
        read += 1;
    }
    assert_eq!(read, 2);
}
