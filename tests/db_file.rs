//! Smoke tests for the Debconf::DbDriver::File backend.

use sigmaos_debconf::db;
use std::io::Write;

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let conf = r#"Config: configdb
Templates: templatedb

Name: configdb
Driver: File
Filename: DBPATH/config.dat
Mode: 0600

Name: templatedb
Driver: File
Filename: DBPATH/templates.dat
Mode: 0600
"#;
    let data = conf.replace("DBPATH", dir.path().to_str().unwrap());
    std::fs::write(dir.path().join("debconf.conf"), data).unwrap();
    // seed config.dat with one record
    let mut f = std::fs::File::create(dir.path().join("config.dat")).unwrap();
    write!(
        f,
        "Name: pkg/question\nTemplate: pkg/template\nValue: answer\nOwners: pkg\n\n"
    )
    .unwrap();
    dir
}

#[test]
fn file_driver_roundtrip() {
    let dir = fixture();
    db::reset();
    db::config::load_config_file(Some(dir.path().join("debconf.conf").to_str().unwrap())).unwrap();
    let drv = db::driver("configdb").expect("configdb registered");
    assert!(drv.exists("pkg/question"));
    assert_eq!(
        drv.getfield("pkg/question", "value").as_deref(),
        Some("answer")
    );
    assert_eq!(
        drv.getfield("pkg/question", "template").as_deref(),
        Some("pkg/template")
    );
    assert_eq!(drv.owners("pkg/question"), vec!["pkg".to_string()]);
    // setfield marks dirty; shutdown rewrites file
    drv.setfield("pkg/question", "value", "new");
    drv.shutdown();
    let data = std::fs::read_to_string(dir.path().join("config.dat")).unwrap();
    assert!(data.contains("Value: new"), "got: {}", data);
    db::reset();
}
