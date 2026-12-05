use super::fullscreen_multi_output::{Input, place};
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1 as lock_manager, ext_session_lock_v1 as lock,
};

const CTRL: u32 = 29;
const ALT: u32 = 56;
const CAPS_LOCK: u32 = 58;
const RIGHT: u32 = 106;
const UP: u32 = 103;
const DOWN: u32 = 108;
const F11: u32 = 87;

fn tap(input: &Input, key: u32) {
    input.key(key, true);
    input.key(key, false);
}

fn geometry(input: &Input, id: u64) -> serde_json::Value {
    input.state()["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|window| window["id"] == id)
        .unwrap()["client_geometry"]
        .clone()
}

fn focused_pair_on_primary(fixture: &mut Fixture) -> (RustConnection, u64, u64) {
    let (x11, _) = x11rb::connect(Some(&fixture.display)).unwrap();
    x11_window(&x11, "snap bystander");
    let other = fixture.node("snap bystander").id;
    x11_window(&x11, "snap target");
    let target = fixture.node("snap target").id;
    place(fixture, other, false);
    place(fixture, target, false);
    request_native_focus(fixture, target);
    (x11, target, other)
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; nested host focus loss"]
fn snap_chord_clears_after_host_focus_loss() {
    let mut fixture = Fixture::with_two_outputs(
        "animations:\n enabled false\nend\ninput:\n focus-mode \"click\"\nend\n",
    );
    let input = Input::new(&fixture);
    let (_x11, target, other) = focused_pair_on_primary(&mut fixture);
    let unsnapped = geometry(&input, target);
    input.key(CTRL, true);
    input.key(ALT, true);
    tap(&input, UP);
    let snapped = wait_for("target configured to the top half", || {
        let rect = geometry(&input, target);
        (rect[2].as_i64()? > unsnapped[2].as_i64()?).then_some(rect)
    });

    // The host stops delivering events; Halley cannot observe the release.
    input.command("host-focus-lost");
    request_native_focus(&mut fixture, other);
    let other_before = geometry(&input, other);
    tap(&input, DOWN);
    assert_ne!(
        geometry(&input, other),
        other_before,
        "host focus loss retained the former snap target"
    );
    assert_eq!(geometry(&input, target), snapped);
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; XKB remapped Ctrl"]
fn snap_chord_tracks_remapped_ctrl_press_and_release() {
    let mut fixture = Fixture::with_two_outputs(concat!(
        "animations:\n enabled false\nend\ninput:\n focus-mode \"click\"\n",
        " keyboard:\n  options \"ctrl:nocaps\"\n end\nend\n",
    ));
    let input = Input::new(&fixture);
    let (_x11, target, other) = focused_pair_on_primary(&mut fixture);

    let unsnapped = geometry(&input, target);
    input.key(CAPS_LOCK, true);
    input.key(ALT, true);
    tap(&input, UP);
    wait_for(
        "remapped Ctrl configured the target to the top half",
        || (geometry(&input, target)[2].as_i64()? > unsnapped[2].as_i64()?).then_some(()),
    );

    request_native_focus(&mut fixture, other);
    let other_before = geometry(&input, other);
    tap(&input, UP);
    assert_eq!(geometry(&input, other), other_before);
    wait_for("remapped Ctrl unsnapped the latched target", || {
        (geometry(&input, target) == unsnapped).then_some(())
    });

    input.key(CAPS_LOCK, false);
    input.key(CAPS_LOCK, true);
    tap(&input, DOWN);
    assert_ne!(
        geometry(&input, other),
        other_before,
        "releasing remapped Ctrl did not clear the latch"
    );
    assert_eq!(geometry(&input, target), unsnapped);
}

impl Dispatch<lock::ExtSessionLockV1, Arc<AtomicBool>> for NativeState {
    fn event(
        _: &mut Self,
        _: &lock::ExtSessionLockV1,
        event: lock::Event,
        locked: &Arc<AtomicBool>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let lock::Event::Locked = event {
            locked.store(true, Ordering::Relaxed);
        }
    }
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; locks only the test compositor"]
fn snap_chord_tracks_modifier_continuity_through_session_lock() {
    for released in [None, Some(CTRL), Some(ALT)] {
        let mut fixture = Fixture::with_two_outputs(
            "animations:\n enabled false\nend\ninput:\n focus-mode \"click\"\nend\n",
        );
        let input = Input::new(&fixture);
        let (_x11, target, other) = focused_pair_on_primary(&mut fixture);
        let unsnapped = geometry(&input, target);

        input.key(CTRL, true);
        input.key(ALT, true);
        tap(&input, UP);
        let snapped = wait_for("target configured to the top half", || {
            let rect = geometry(&input, target);
            (rect[2].as_i64()? > unsnapped[2].as_i64()?).then_some(rect)
        });

        let (mut queue, mut state) = native_connection(&fixture);
        let manager: lock_manager::ExtSessionLockManagerV1 = state.registry.as_ref().unwrap().bind(
            state.globals["ext_session_lock_manager_v1"],
            1,
            &queue.handle(),
            (),
        );
        let locked = Arc::new(AtomicBool::new(false));
        let lock = manager.lock(&queue.handle(), locked.clone());
        wait_for("nested lock confirmed", || {
            queue.roundtrip(&mut state).unwrap();
            locked.load(Ordering::Relaxed).then_some(())
        });
        if let Some(key) = released {
            // Both events go through the lock path; the chord is depressed again
            // before unlock, so merely checking the state at unlock is too late.
            input.key(key, false);
            input.key(key, true);
        }
        tap(&input, UP);
        assert_eq!(geometry(&input, target), snapped, "snapped while locked");
        lock.unlock_and_destroy();
        queue.roundtrip(&mut state).unwrap();

        request_native_focus(&mut fixture, other);
        let other_before = geometry(&input, other);
        tap(&input, UP);
        if let Some(key) = released {
            assert_ne!(
                geometry(&input, other),
                other_before,
                "release of {key} during lock left a stale latch"
            );
            assert_eq!(geometry(&input, target), snapped);
        } else {
            wait_for(
                "continuously held chord unsnapped the original target after unlock",
                || (geometry(&input, target) == unsnapped).then_some(()),
            );
            assert_eq!(geometry(&input, other), other_before);
        }
    }
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; global binding in a cluster"]
fn snap_chord_global_binding_respects_the_selected_outputs_cluster() {
    let mut fixture = Fixture::with_two_outputs(
        "animations:\n enabled false\nend\ninput:\n focus-mode \"click\"\nend\n",
    );
    let input = Input::new(&fixture);
    let cluster = wait_for("startup cluster on winit", || {
        match fixture.request(Request::Cluster(ClusterRequest::List { output: None })) {
            Response::ClusterList(list) => list
                .outputs
                .into_iter()
                .flat_map(|output| output.clusters)
                .find(|cluster| cluster.output == "winit"),
            _ => None,
        }
    });
    let (x11, _) = x11rb::connect(Some(&fixture.display)).unwrap();
    let _target_window = x11_window(&x11, "snap target");
    let target = fixture.node("snap target").id;
    place(&mut fixture, target, true);
    request_native_focus(&mut fixture, target);
    let unsnapped = geometry(&input, target);

    input.key(CTRL, true);
    input.key(ALT, true);
    tap(&input, F11);
    let snapped = wait_for("global binding configured the Field target", || {
        let rect = geometry(&input, target);
        (rect[2].as_i64()? > unsnapped[2].as_i64()?).then_some(rect)
    });

    fixture.ack(Request::Cluster(ClusterRequest::Open {
        target: ClusterTarget::Id(cluster.id),
        output: Some(cluster.output.clone()),
    }));
    wait_for("selected output has an active cluster", || {
        match fixture.request(Request::Cluster(ClusterRequest::Inspect {
            target: ClusterTarget::Id(cluster.id),
            output: Some(cluster.output.clone()),
        })) {
            Response::ClusterInfo(info) if info.summary.active => {
                (input.state()["selected_output"] == cluster.output).then_some(())
            }
            _ => None,
        }
    });
    tap(&input, F11);
    assert_eq!(
        geometry(&input, target),
        snapped,
        "global snap bypassed the selected output's cluster"
    );

    request_native_focus(&mut fixture, target);
    assert_eq!(input.state()["selected_output"], "winit-2");
    tap(&input, F11);
    wait_for("global binding unsnapped the target on the Field", || {
        (geometry(&input, target) == unsnapped).then_some(())
    });
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; two-output raw-key snapping"]
fn snap_chord_keeps_its_window_after_crossing_outputs_until_either_modifier_is_released() {
    for released_modifier in [CTRL, ALT] {
        let mut fixture = Fixture::with_two_outputs(
            "animations:\n enabled false\nend\ninput:\n focus-mode \"click\"\nend\n",
        );
        let input = Input::new(&fixture);
        let (_x11, target, other) = focused_pair_on_primary(&mut fixture);
        assert_eq!(input.state()["selected_output"], "winit");

        input.key(CTRL, true);
        input.key(ALT, true);
        for _ in 0..3 {
            tap(&input, RIGHT);
            if fixture.node("snap target").output.as_deref() == Some("winit-2") {
                break;
            }
        }
        assert_eq!(
            fixture.node("snap target").output.as_deref(),
            Some("winit-2")
        );

        // Explicitly select the original output's other window. This also
        // covers focus changes while the chord is held, without relying on timing.
        request_native_focus(&mut fixture, other);
        assert_eq!(input.state()["selected_output"], "winit");
        let target_before = wait_for(
            "target configured to the second monitor's left half",
            || {
                let rect = geometry(&input, target);
                (rect[2].as_i64()? < rect[3].as_i64()?).then_some(rect)
            },
        );
        let other_before = geometry(&input, other);
        tap(&input, RIGHT);
        assert_eq!(
            geometry(&input, other),
            other_before,
            "snap retargeted to the bystander"
        );
        let target_next_half = geometry(&input, target);
        assert!(target_next_half[0].as_i64().unwrap() > target_before[0].as_i64().unwrap());
        tap(&input, UP);
        let target_after = wait_for("latched target configured to the top half", || {
            let rect = geometry(&input, target);
            (rect[2].as_i64()? > target_next_half[2].as_i64()?
                && rect[3].as_i64()? < target_next_half[3].as_i64()?)
            .then_some(rect)
        });
        assert_eq!(geometry(&input, other), other_before);
        assert_eq!(
            fixture.node("snap target").output.as_deref(),
            Some("winit-2")
        );

        input.key(released_modifier, false);
        input.key(released_modifier, true);
        tap(&input, DOWN);
        assert_ne!(
            geometry(&input, other),
            other_before,
            "fresh chord did not pick the newly focused window"
        );
        assert_eq!(geometry(&input, target), target_after);
    }
}
