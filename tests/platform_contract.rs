use capra::platform;
#[test]
fn replacing_saved_settings_and_publishing_do_not_overwrite_video() {
    let root = std::env::temp_dir().join(format!("capra-publish-contract-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("來源 暫存.bin");
    let target = root.join("已存在.bin");
    std::fs::write(&source, b"new").unwrap();
    std::fs::write(&target, b"old").unwrap();
    assert_eq!(
        platform::publish_no_replace(&source, &target)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"old");
    platform::replace_file(&source, &target).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
    platform::sync_file(&target).unwrap();
    platform::sync_directory(&root).unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn ipc_forwards_actions_and_excludes_another_owner() {
    use capra::platform::{Instance, InstanceResult};
    let dir = std::env::temp_dir().join(format!("capra-ipc-contract-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let InstanceResult::Primary(primary) = Instance::start(&dir, "focus").unwrap() else {
        panic!("unexpected secondary")
    };
    assert!(matches!(
        Instance::start(&dir, "toggle").unwrap(),
        InstanceResult::Forwarded
    ));
    assert_eq!(
        primary
            .events
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap(),
        "toggle"
    );
    drop(primary);
    assert!(matches!(
        Instance::start(&dir, "focus").unwrap(),
        InstanceResult::Primary(_)
    ));
    std::fs::remove_dir_all(dir).unwrap();
}
