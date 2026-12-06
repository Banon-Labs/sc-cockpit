//! Checks against the developer's real install. Ignored by default; run with
//! `cargo test -- --ignored`. Expected values are the ones SOURCES.md records
//! for LIVE 4.10.201.48085.

use std::path::PathBuf;

use sc_cockpit_core::keybinds::{DefaultProfile, Effective, effective, evdev_code, parse_actionmaps};
use sc_cockpit_core::{cryxml, discovery, gamelog, p4k};

fn live() -> discovery::Channel {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let inst = discovery::find_install(discovery::config_home().as_deref(), home.as_deref()).expect("install found");
    inst.channels().into_iter().find(|c| c.name == "LIVE").expect("LIVE channel")
}

#[test]
#[ignore]
fn discovery_and_manifest() {
    let ch = live();
    let m = ch.manifest.as_ref().expect("manifest");
    assert!(m.version.as_deref().is_some_and(|v| v.starts_with("4.")), "{m:?}");
    assert!(ch.game_log().is_file());
    assert!(ch.actionmaps().is_file());
}

#[test]
#[ignore]
fn game_log_parses_and_shows_the_last_telemetry_setup() {
    let ch = live();
    let bytes = std::fs::read(ch.game_log()).unwrap();
    let es = gamelog::parse_all(&bytes);
    assert!(es.len() > 100);
    assert!(es.iter().all(|e| !e.timestamp.is_empty()));
    let t = gamelog::TelemetrySetup::from_entries(&es);
    println!("Game.log telemetry: {t:?}");
}

#[test]
#[ignore]
fn rebinds_and_default_profile() {
    let ch = live();
    let rebinds = parse_actionmaps(&std::fs::read_to_string(ch.actionmaps()).unwrap()).unwrap();
    let m = p4k::find(&ch.data_p4k(), "Data\\Libs\\Config\\defaultProfile.xml").unwrap();
    let raw = p4k::read(&ch.data_p4k(), &m, 16 << 20).unwrap();
    assert_eq!(raw.len(), 184_081, "size recorded in SOURCES.md");
    let root = cryxml::parse(&raw).unwrap();
    assert_eq!(root.tag, "profile");
    let p = DefaultProfile::from_element(&root);
    assert_eq!(p.modes.len(), 18);
    let with_key = p.actions.values().flatten().filter(|a| !a.keyboard.is_empty()).count();
    println!("actions with a default keyboard key: {with_key}");
    assert!(with_key >= 514);
    // Every default key name is either in the key table or a non-keyboard input.
    let non_key = |n: &str| n.starts_with("mouse") || n.starts_with("mwheel") || n.starts_with("hmd_") || n.starts_with("maxis");
    for a in p.actions.values().flatten() {
        for c in &a.keyboard {
            for n in c.modifiers.iter().chain([&c.key]) {
                assert!(evdev_code(n).is_some() || non_key(n), "{}: unknown key name {n}", a.action);
            }
        }
    }
    assert_eq!(p.actions["v_toggle_all_doors"][0].keyboard, vec![], "no default key, SOURCES.md");
    for (action, key) in [("v_toggle_all_doors", "insert"), ("v_toggle_all_doorlocks", "delete"), ("v_master_mode_cycle", "semicolon")] {
        match effective(action, &rebinds, &p) {
            Effective::Rebound(c) => assert_eq!(c.key, key, "{action}"),
            other => panic!("{action}: {other:?}"),
        }
    }
}

#[test]
#[ignore]
fn fill_plan_and_round_trip_on_the_real_file() {
    use sc_cockpit_core::buttons::ButtonList;
    use sc_cockpit_core::fill;
    let ch = live();
    let p4k_path = ch.data_p4k();
    let m = p4k::find(&p4k_path, "Data\\Libs\\Config\\defaultProfile.xml").unwrap();
    let d = DefaultProfile::from_element(&cryxml::parse(&p4k::read(&p4k_path, &m, 16 << 20).unwrap()).unwrap());
    let xml = std::fs::read_to_string(ch.actionmaps()).unwrap();
    let rb = parse_actionmaps(&xml).unwrap();
    let used = fill::used_keys(&d, &rb);
    let spare: Vec<&str> = fill::CANDIDATES.iter().copied().filter(|k| !used.contains(*k)).collect();
    println!("spare keys: {spare:?}");
    let plan = fill::plan(&ButtonList::builtin(), &d, &rb);
    println!("plan: {plan:?}");
    for a in ["v_toggle_all_doors", "v_toggle_all_doorlocks", "v_master_mode_cycle"] {
        println!("{a} in actionmaps: {:?}", d.actions[a].iter().map(|x| &x.actionmap).collect::<Vec<_>>());
    }
    // In memory only: as if the three door/lock/master-mode rebinds were missing.
    let fake = vec![fill::Fill { actionmap: "spaceship_general".into(), action: "v_lights".into(), key: spare[0].into() }];
    let out = fill::insert(&xml, &fake).unwrap();
    assert_eq!(fill::remove(&out, &fake).unwrap(), xml);
}
