//! Reproduce GTK4's redundant unset_fullscreen at the start of a CSD drag.
use super::fullscreen_multi_output::Input;
use super::*;

struct Document(Child);
impl Drop for Document {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn document(fixture: &Fixture) -> (Document, String) {
    // A standalone one-page PDF avoids depending on the user's documents.
    let stream = b"BT /F1 24 Tf 60 760 Td (Halley resize and titlebar drag test) Tj ET\n";
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
        [format!("<< /Length {} >>\nstream\n", stream.len()).as_bytes(), stream, b"endstream"].concat(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ];
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![0];
    for (i, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        pdf.extend_from_slice(object);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).as_bytes());
    for offset in &offsets[1..] {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len()
        )
        .as_bytes(),
    );
    let path = fixture.path.join("resize-drag.pdf");
    fs::write(&path, pdf).unwrap();
    let socket = fs::read_dir(&fixture.path)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("wayland-")
                && p.extension().is_none()
        })
        .unwrap();
    let log = File::create(fixture.path.join("zathura.log")).unwrap();
    let child = Command::new("zathura")
        .args(["--config-dir"])
        .arg(fixture.path.join("zathura-config"))
        .arg("--data-dir")
        .arg(fixture.path.join("zathura-data"))
        .arg("--cache-dir")
        .arg(fixture.path.join("zathura-cache"))
        .arg(&path)
        .env("GDK_BACKEND", "wayland")
        .env("WAYLAND_DEBUG", "client")
        .env("WAYLAND_DISPLAY", socket)
        .env("XDG_RUNTIME_DIR", &fixture.path)
        .env("XDG_CONFIG_HOME", fixture.path.join("config"))
        .env("XDG_CACHE_HOME", fixture.path.join("cache"))
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log))
        .spawn()
        .unwrap();
    (Document(child), path.to_string_lossy().into_owned())
}

fn rect(input: &Input, id: u64) -> [i64; 4] {
    presented_rect(window(&input.state(), id).unwrap()).unwrap()
}

fn window(state: &serde_json::Value, id: u64) -> Option<&serde_json::Value> {
    state["windows"].as_array()?.iter().find(|w| w["id"] == id)
}

fn presented_rect(window: &serde_json::Value) -> Option<[i64; 4]> {
    let rect = window["rect"].as_array()?;
    Some(std::array::from_fn(|i| rect[i].as_i64().unwrap()))
}

fn drag_titlebar(input: &Input, id: u64, before: [i64; 4]) {
    let x = before[0] as f64 + before[2] as f64 * 0.3;
    let y = before[1] as f64 + 16.0; // Inside GTK4's client-side title bar.
    input.motion(x, y);
    input.button(272, true);
    input.motion(x + 15.0, y + 3.0);
    wait_for("GTK titlebar move request without a size reset", || {
        let current = rect(input, id);
        assert_eq!(
            current[2..],
            before[2..],
            "drag request resized the client: {before:?} -> {current:?}"
        );
        let state = input.state();
        (state["pending_move"] == true || state["moving"] == true).then_some(())
    });
    input.motion(x + 55.0, y + 12.0);
    wait_for(
        "active titlebar drag retains the resized dimensions",
        || {
            let current = rect(input, id);
            assert_eq!(
                current[2..],
                before[2..],
                "active drag resized the client: {before:?} -> {current:?}"
            );
            (input.state()["moving"] == true && current[..2] != before[..2]).then_some(())
        },
    );
    input.button(272, false);
    wait_for("titlebar move finishes", || {
        (input.state()["moving"] == false).then_some(())
    });
    assert_eq!(rect(input, id)[2..], before[2..]);
    // GTK may attach its response buffer after the move request and release.
    for _ in 0..10 {
        thread::sleep(Duration::from_millis(20));
        assert_eq!(
            rect(input, id)[2..],
            before[2..],
            "late resize after titlebar drag"
        );
    }
}

#[test]
#[ignore = "requires Wayland, XWayland, GTK4 Zathura and a PDF plugin; real CSD pointer drags"]
fn zathura_keyboard_and_corner_resize_survive_titlebar_drag() {
    let mut fixture = Fixture::with_two_outputs("animations:\n enabled false\nend\n");
    let input = Input::new(&fixture);
    let (_document, title) = document(&fixture);
    let id = fixture.node(&title).id;
    let initial = rect(&input, id);
    input.key(66, true); // F8: resize-window-right through production key handling.
    input.key(66, false);
    wait_for("Zathura accepts horizontal keyboard resize", || {
        (rect(&input, id)[2] > initial[2]).then_some(())
    });
    input.key(67, true); // F9: resize-window-down.
    input.key(67, false);
    let resized = wait_for("Zathura accepts keyboard resizing", || {
        let current = rect(&input, id);
        (current[2] > initial[2] && current[3] > initial[3]).then_some(current)
    });
    drag_titlebar(&input, id, resized);
    let before = rect(&input, id);
    let x = (before[0] + before[2] + 1) as f64;
    let y = (before[1] + before[3] + 1) as f64;
    input.motion(x, y);
    assert_eq!(input.button(272, true)["resizing"], true);
    input.motion(x - 70.0, y - 50.0);
    input.button(272, false);
    let resized = wait_for("Zathura accepts corner resizing", || {
        let current = rect(&input, id);
        (current[2] < before[2] && current[3] < before[3]).then_some(current)
    });
    drag_titlebar(&input, id, resized);
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; redundant unset_fullscreen"]
fn windowed_unfullscreen_ack_preserves_latest_requested_size() {
    let fixture = Fixture::with_two_outputs("animations:\n enabled false\nend\n");
    let input = Input::new(&fixture);
    let (mut queue, mut client) = native_window(&fixture);
    client.resize_for_configures = true;
    input.key(66, true);
    input.key(66, false);
    wait_for("client acknowledges keyboard resize", || {
        queue.roundtrip(&mut client).unwrap();
        (client.configured_size.0 > 240).then_some(())
    });
    let resized = client.configured_size;
    let count = client.configure_count;
    client.toplevel.as_ref().unwrap().unset_fullscreen();
    wait_for("required configure for redundant unset_fullscreen", || {
        queue.roundtrip(&mut client).unwrap();
        (client.configure_count > count).then_some(())
    });
    assert_eq!(client.configured_size, resized);
    assert!(!client.configured_fullscreen);
    // A second resize is sent but not yet acknowledged when unset arrives.
    input.key(67, true);
    input.key(67, false);
    let count = client.configure_count;
    client.toplevel.as_ref().unwrap().unset_fullscreen();
    wait_for(
        "configure preserves the unacknowledged resize target",
        || {
            queue.roundtrip(&mut client).unwrap();
            (client.configure_count >= count + 2).then_some(())
        },
    );
    assert_eq!(client.configured_size, (resized.0, resized.1 + 80));
    client.toplevel.as_ref().unwrap().set_maximized();
    wait_for("maximize configure", || {
        queue.roundtrip(&mut client).unwrap();
        client.configured_maximized.then_some(())
    });
    let maximized = client.configured_size;
    let count = client.configure_count;
    client.toplevel.as_ref().unwrap().unset_fullscreen();
    wait_for("redundant fullscreen exit preserves maximize", || {
        queue.roundtrip(&mut client).unwrap();
        (client.configure_count > count).then_some(())
    });
    assert!(client.configured_maximized);
    assert!(!client.configured_fullscreen);
    assert_eq!(client.configured_size, maximized);
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; real pointer drag"]
fn resize_assist_grabs_outside_and_preserves_client_clicks() {
    let mut fixture = Fixture::with_two_outputs("animations:\n enabled false\nend\n");
    let input = Input::new(&fixture);
    let (mut queue, mut client) = native_window(&fixture);
    client.resize_for_configures = true;
    let (_pointer, _warp) = super::pointer_warp::bind(&mut queue, &mut client);
    let id = fixture.node("surviving native window").id;
    let [left, top, width, height] = rect(&input, id);
    let (x, y) = ((left + width + 7) as f64, (top + height / 2) as f64);
    // Default 3 px frame plus 4 logical px of outside forgiveness.
    input.motion(x, y);
    thread::sleep(Duration::from_millis(200)); // prove the static hit, not velocity
    let press = input.button(272, true);
    if press["resizing"] != true {
        input.button(272, false);
    }
    assert_eq!(
        press["resizing"], true,
        "a near miss outside the border must start resize"
    );
    input.motion(x + 37.0, y);
    input.button(272, false);
    wait_for("client receives a horizontal-only resize", || {
        queue.roundtrip(&mut client).unwrap();
        (client.configured_size.0 == width as i32 + 37).then_some(())
    });
    assert_eq!(client.configured_size.1, height as i32);
    assert!(
        client.pointer_buttons.is_empty(),
        "no stray client button for compositor drag"
    );

    let [left, top, width, height] = rect(&input, id);
    input.motion((left + width - 8) as f64, (top + height / 2) as f64);
    input.button(272, true);
    input.button(272, false);
    queue.roundtrip(&mut client).unwrap();
    assert_eq!(
        client.pointer_buttons.len(),
        2,
        "clicks just inside content must still reach the app"
    );
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; real pointer drag and reload"]
fn resize_assist_velocity_corner_and_live_disable() {
    let mut fixture = Fixture::with_two_outputs(
        "animations:\n enabled false\nend\ndecorations:\n resize-assist:\n  outside-px 0\n end\nend\n",
    );
    let input = Input::new(&fixture);
    let (mut queue, mut client) = native_window(&fixture);
    client.resize_for_configures = true;
    let node = fixture.node("surviving native window").id;
    let setup = |fixture: &mut Fixture, width: u16, enabled: bool| {
        let Response::ResizeAssist(info) = fixture.request(Request::ResizeAssist) else {
            panic!("resize settings unavailable");
        };
        assert_eq!(
            info.config_path.as_deref(),
            fixture.path.join("halley.rune").to_str()
        );
        assert!(info.border_resize);
        assert_eq!(info.outside_px, width);
        info.enabled == enabled
    };
    assert!(setup(&mut fixture, 0, true));
    let [left, top, width, height] = rect(&input, node);
    let (x, y) = ((left + width + 10) as f64, (top + height + 10) as f64);
    let approach = || {
        input.motion(x + 26.0, y + 24.0);
        thread::sleep(Duration::from_millis(12));
        input.motion(x, y);
    };
    let click = || {
        let resizing = input.button(272, true)["resizing"] == true;
        input.button(272, false);
        resizing
    };
    approach();
    thread::sleep(Duration::from_millis(200));
    assert!(
        !click(),
        "the adaptive area must expire on a stationary pointer"
    );
    // A modifier on the same near miss must not select the resize target.
    input.key(56, true);
    approach();
    assert!(!click());
    input.key(56, false);

    approach();
    let press = input.button(272, true);
    assert_eq!(
        press["resizing"], true,
        "fast diagonal approach must catch the corner"
    );
    input.motion(x + 25.0, y + 18.0);
    input.button(272, false);
    wait_for("client receives a two-axis corner resize", || {
        queue.roundtrip(&mut client).unwrap();
        (client.configured_size == (width as i32 + 25, height as i32 + 18)).then_some(())
    });

    let path = fixture.path.join("halley.rune");
    let config = fs::read_to_string(&path)
        .unwrap()
        .replace("  outside-px 0\n", "  outside-px 0\n  enabled false\n");
    fs::write(path, config).unwrap();
    fixture.ack(Request::ConfigReload);
    wait_for("disabled resize assist readback", || {
        setup(&mut fixture, 0, false).then_some(())
    });
    let [left, top, width, height] = rect(&input, node);
    let (x, y) = ((left + width + 10) as f64, (top + height / 2) as f64);
    input.motion(x + 26.0, y);
    thread::sleep(Duration::from_millis(12));
    input.motion(x, y);
    assert!(!click(), "reload disables adaptive sizing immediately");
    input.motion(x - 9.0, y);
    assert!(click(), "the normal visible resize border still works");
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; adjacent client hit test"]
fn resize_assist_does_not_steal_adjacent_window_clicks() {
    let mut fixture = Fixture::with_two_outputs(
        "animations:\n enabled false\nend\nfield:\n gap 0\nend\ndecorations:\n resize-assist:\n  outside-px 24\n end\nend\n",
    );
    let input = Input::new(&fixture);
    let (mut top_queue, mut top_client) = native_window(&fixture);
    let first = fixture.node("surviving native window");
    let (mut queue, mut client) = native_window_named(
        &fixture,
        "Near resize area",
        "halley.near-resize",
        [0, 0, 0, u32::MAX],
    );
    let second = fixture.node("Near resize area");
    let (_pointer, _warp) = super::pointer_warp::bind(&mut queue, &mut client);
    let (_first_pointer, _first_warp) = super::pointer_warp::bind(&mut top_queue, &mut top_client);
    super::fullscreen_multi_output::place(&mut fixture, first.id, false);
    super::fullscreen_multi_output::place(&mut fixture, second.id, false);
    for (id, x) in [
        (first.id, 90),
        (second.id, 90 + first.width.round() as i32 + 10),
    ] {
        fixture.ack(Request::Node(NodeRequest::MoveTo {
            x,
            y: 160,
            selector: Some(NodeSelector::Id(id)),
            output: None,
        }));
    }
    request_native_focus(&mut fixture, first.id);
    // Observe both presented rectangles in the same snapshot. Reading them in
    // separate input cycles can compare positions from different camera frames.
    wait_for(
        "adjacent client receives pointer enter in the resize halo",
        || {
            let snapshot = input.state();
            let geometry = |id| -> Option<[i64; 4]> {
                let window = window(&snapshot, id)?;
                (window["camera_settled"] == true).then_some(())?;
                presented_rect(window)
            };
            let [first_left, _, first_width, _] = geometry(first.id)?;
            let [left, top, _, height] = geometry(second.id)?;
            let gap = left + 8 - first_left - first_width;
            if !(4..=27).contains(&gap) {
                return None;
            }
            input.motion((left + 8) as f64, (top + height / 2) as f64);
            queue.roundtrip(&mut client).unwrap();
            client.pointer_warp.enter.is_some().then_some(())
        },
    );
    assert_eq!(input.button(272, true)["resizing"], false);
    input.button(272, false);
    queue.roundtrip(&mut client).unwrap();
    top_queue.roundtrip(&mut top_client).unwrap();
    assert_eq!(client.pointer_buttons.len(), 2);
    assert!(top_client.pointer_buttons.is_empty());
}

fn place_at(fixture: &mut Fixture, id: u64, x: i32, y: i32) {
    super::fullscreen_multi_output::place(fixture, id, false);
    fixture.ack(Request::Node(NodeRequest::MoveTo {
        x,
        y,
        selector: Some(NodeSelector::Id(id)),
        output: None,
    }));
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; overlapping client drag"]
fn resize_assist_visible_edge_beats_only_the_window_behind_it() {
    let mut fixture = Fixture::with_two_outputs(
        "animations:\n enabled false\nend\ninput:\n focus-mode \"hover\"\nend\ndecorations:\n resize-assist:\n  velocity-px 0\n  dwell-ms 0\n end\nend\n",
    );
    let input = Input::new(&fixture);
    let (mut edge_queue, mut edge_client) = native_window(&fixture);
    let edge = fixture.node("surviving native window").id;
    let (mut cover_queue, mut cover_client) =
        native_window_named(&fixture, "Overlapping client", "halley.cover", [0; 4]);
    let cover = fixture.node("Overlapping client").id;
    let (mut key_queue, mut key_client) =
        native_window_named(&fixture, "Keyboard client", "halley.keyboard", [0; 4]);
    let keyboard = fixture.node("Keyboard client").id;
    let _keyboard = observe_keyboard(&mut key_queue, &mut key_client);
    edge_client.resize_for_configures = true;
    let (_edge_pointer, _edge_warp) = super::pointer_warp::bind(&mut edge_queue, &mut edge_client);
    let (_cover_pointer, _cover_warp) =
        super::pointer_warp::bind(&mut cover_queue, &mut cover_client);
    for (id, x, y) in [(edge, 90, 160), (cover, 230, 160), (keyboard, 120, 420)] {
        super::fullscreen_multi_output::place(&mut fixture, id, id != keyboard);
        fixture.ack(Request::Node(NodeRequest::MoveTo {
            x,
            y,
            selector: Some(NodeSelector::Id(id)),
            output: None,
        }));
    }

    let probe = || {
        wait_for("settled overlapping client rectangles on winit-2", || {
            let snapshot = input.state();
            let edge_window = window(&snapshot, edge)?;
            let cover_window = window(&snapshot, cover)?;
            let [left, top, width, height] = presented_rect(edge_window)?;
            let [cover_x, cover_y, cover_w, cover_h] = presented_rect(cover_window)?;
            let (x, y) = (left + width + 7, top + height / 2);
            let output = &snapshot["outputs_geometry"]["winit-2"];
            let output_x = output[0].as_i64()?;
            let output_y = output[1].as_i64()?;
            let output_w = output[2].as_i64()?;
            let output_h = output[3].as_i64()?;
            (edge_window["camera_settled"] == true
                && cover_window["camera_settled"] == true
                && (0..output_w).contains(&x)
                && (0..output_h).contains(&y)
                && (cover_x + 8..cover_x + cover_w - 8).contains(&x)
                && (cover_y + 8..cover_y + cover_h - 8).contains(&y)
                && cover_x < left + width - 8)
                .then_some((
                    (x + output_x) as f64,
                    (y + output_y) as f64,
                    width as i32,
                    height as i32,
                ))
        })
    };

    // Same geometry, opposite stack: the real foreground surface must win.
    request_native_focus(&mut fixture, cover);
    let (x, y, _, _) = probe();
    assert_ne!(input.motion(x, y)["hover_cursor"], "e-resize");
    let press = input.button(272, true);
    input.button(272, false);
    assert_eq!(press["resizing"], false);
    cover_queue.roundtrip(&mut cover_client).unwrap();
    use wayland_client::WEnum::Value;
    use wayland_client::protocol::wl_pointer::ButtonState::{Pressed, Released};
    assert_eq!(
        cover_client.pointer_buttons,
        [(272, Value(Pressed)), (272, Value(Released))]
    );
    cover_client.pointer_buttons.clear();

    // An existing client grab is authoritative even after moving past the
    // now-foreground edge. Exercise another press while that grab is held.
    request_native_focus(&mut fixture, edge);
    let (x, y, _, _) = probe();
    input.motion(x + 24.0, y);
    input.button(273, true);
    assert_ne!(input.motion(x, y)["hover_cursor"], "e-resize");
    let press = input.button(272, true);
    input.button(272, false);
    input.button(273, false);
    assert_eq!(press["resizing"], false);
    cover_queue.roundtrip(&mut cover_client).unwrap();
    assert_eq!(
        cover_client.pointer_buttons,
        [
            (273, Value(Pressed)),
            (272, Value(Pressed)),
            (272, Value(Released)),
            (273, Value(Released))
        ]
    );
    cover_client.pointer_buttons.clear();

    // Bring up the edge owner without moving either client. A near miss on
    // its exposed right edge should resize it, not click the client below.
    request_native_focus(&mut fixture, edge);
    request_native_focus(&mut fixture, keyboard);
    assert_native_focus(&mut fixture, keyboard, &mut key_queue, &mut key_client);
    assert_eq!(input.state()["selected_output"], "winit");
    let (x, y, width, height) = probe();
    let hover = input.motion(x, y);
    key_queue.roundtrip(&mut key_client).unwrap();
    let keyboard_still_focused = key_client.keyboard_focused;
    let press = input.button(272, true);
    input.motion(x + 31.0, y);
    let release = input.button(272, false);
    edge_queue.roundtrip(&mut edge_client).unwrap();
    cover_queue.roundtrip(&mut cover_client).unwrap();
    assert_eq!(
        press["resizing"], true,
        "visible edge lost the drag: lower client buttons={:?}, edge client size={:?}",
        cover_client.pointer_buttons, edge_client.configured_size
    );
    assert_eq!(hover["hover_cursor"], "e-resize");
    assert_eq!(hover["selected_output"], "winit-2");
    assert_eq!(hover["focused"], keyboard);
    assert!(
        keyboard_still_focused,
        "hover took the client's keyboard focus"
    );
    assert_eq!(press["focused"], edge);
    assert_eq!(release["resizing"], false);
    assert!(cover_client.pointer_buttons.is_empty());
    assert!(edge_client.pointer_buttons.is_empty());
    wait_for("foreground client receives horizontal resize", || {
        edge_queue.roundtrip(&mut edge_client).unwrap();
        (edge_client.configured_size == (width + 31, height)).then_some(())
    });

    // Unlike plain pan-field, an explicit binding to pan over windows must
    // still own this exact gesture, and hover must not advertise resize.
    let config = fixture.path.join("halley.rune");
    let text = fs::read_to_string(&config).unwrap().replace(
        "keybinds:\n",
        "keybinds:\n  \"click-left\" \"pan-field-always\"\n",
    );
    fs::write(config, text).unwrap();
    fixture.ack(Request::ConfigReload);
    let (x, y, _, _) = probe();
    wait_for("alternate binding removes the resize cue", || {
        input.motion(x, y)["hover_cursor"].is_null().then_some(())
    });
    let press = input.button(272, true);
    input.button(272, false);
    assert_eq!(press["resizing"], false);
    assert_eq!(press["panning"], true);
}

fn right_halo(input: &Input, id: u64) -> (f64, f64) {
    let [left, top, width, height] = rect(input, id);
    ((left + width + 7) as f64, (top + height / 2) as f64)
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; hover and press focus"]
fn resize_assist_hover_does_not_focus_a_window_from_empty_field() {
    let mut fixture = Fixture::with_two_outputs(
        "animations:\n enabled false\nend\ninput:\n focus-mode \"hover\"\nend\n",
    );
    let input = Input::new(&fixture);
    let _first = native_window(&fixture);
    let first = fixture.node("surviving native window").id;
    let (mut queue, mut client) =
        native_window_named(&fixture, "Other focus", "halley.other", [0; 4]);
    let other = fixture.node("Other focus").id;
    let _keyboard = observe_keyboard(&mut queue, &mut client);
    place_at(&mut fixture, first, 90, 160);
    place_at(&mut fixture, other, 480, 160);
    request_native_focus(&mut fixture, other);
    assert_native_focus(&mut fixture, other, &mut queue, &mut client);

    let hover = wait_for("hover motion outside a settled frame", || {
        let snapshot = input.state();
        let first_window = window(&snapshot, first)?;
        (first_window["camera_settled"] == true).then_some(())?;
        let frame = presented_rect(first_window)?;
        let [left, top, width, height] = frame;
        let hover = input.motion((left + width + 7) as f64, (top + height / 2) as f64);
        if presented_rect(window(&hover, first)?)? != frame {
            request_native_focus(&mut fixture, other);
            return None;
        }
        Some(hover)
    });
    assert_eq!(hover["hover_cursor"], "e-resize");
    assert_eq!(
        hover["focused"], other,
        "a halo is not window hover: {hover}"
    );
    queue.roundtrip(&mut client).unwrap();
    assert!(client.keyboard_focused);
    let press = input.button(272, true);
    input.button(272, false);
    assert_eq!(press["resizing"], true);
    assert_eq!(press["focused"], first, "a successful resize can focus");
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; pinned window"]
fn resize_assist_does_not_offer_resize_for_a_pinned_window() {
    let mut fixture = Fixture::with_output_layout("0,0,1280,0");
    let input = Input::new(&fixture);
    let _client = native_window(&fixture);
    let id = fixture.node("surviving native window").id;
    request_native_focus(&mut fixture, id);
    let (x, y) = right_halo(&input, id);
    assert_eq!(input.motion(x, y)["hover_cursor"], "e-resize");
    input.key(63, true); // F5, toggle-focused-pin in the layout fixture.
    input.key(63, false);
    assert!(fixture.node("surviving native window").pinned);
    assert_eq!(input.state()["hover_cursor"], serde_json::Value::Null);

    let (x, y) = right_halo(&input, id);
    assert_eq!(input.motion(x, y)["hover_cursor"], serde_json::Value::Null);
    let press = input.button(272, true);
    input.button(272, false);
    assert_eq!(press["resizing"], false);
    // Also avoid offering resize on the real border, where drag is rejected.
    assert_eq!(
        input.motion(x - 6.0, y)["hover_cursor"],
        serde_json::Value::Null
    );
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; binding precedence"]
fn resize_assist_beats_plain_left_pan_only_in_the_halo() {
    let mut fixture = Fixture::with_two_outputs("animations:\n enabled false\nend\n");
    let input = Input::new(&fixture);
    let path = fixture.path.join("halley.rune");
    let config = fs::read_to_string(&path)
        .unwrap()
        .replace("keybinds:\n", "keybinds:\n  \"click-left\" \"pan-field\"\n");
    fs::write(path, config).unwrap();
    fixture.ack(Request::ConfigReload);
    let (mut queue, mut client) = native_window(&fixture);
    client.resize_for_configures = true;
    let id = fixture.node("surviving native window").id;
    place_at(&mut fixture, id, 90, 160);
    let (x, y) = right_halo(&input, id);
    input.motion(x + 65.0, y);
    wait_for("plain-left Field binding takes effect after reload", || {
        let outside = input.button(272, true);
        input.button(272, false);
        (outside["panning"] == true && outside["resizing"] == false).then_some(())
    });

    assert_eq!(input.motion(x, y)["hover_cursor"], "e-resize");
    let [_, _, width, height] = rect(&input, id);
    let halo_press = input.button(272, true);
    assert_eq!(
        halo_press["panning"], false,
        "the canvas swallowed a resize drag"
    );
    assert_eq!(halo_press["resizing"], true);
    input.motion(x + 31.0, y);
    input.button(272, false);
    wait_for(
        "resize reaches the Wayland client even with plain-left pan",
        || {
            queue.roundtrip(&mut client).unwrap();
            (client.configured_size == (width as i32 + 31, height as i32)).then_some(())
        },
    );
}

#[test]
#[ignore = "requires Chromium, Wayland, XWayland and HALLEY_TEST_WINIT_SERVER"]
fn resize_assist_beats_plain_left_pan_at_a_chromium_corner() {
    let mut fixture = Fixture::with_two_outputs(
        "animations:\n enabled false\nend\ndecorations:\n resize-assist:\n  outside-px 24\n  corner-px 48\n  velocity-px 0\n  dwell-ms 0\n end\nend\n",
    );
    let input = Input::new(&fixture);
    let path = fixture.path.join("halley.rune");
    let config = fs::read_to_string(&path)
        .unwrap()
        .replace("keybinds:\n", "keybinds:\n  \"click-left\" \"pan-field\"\n");
    fs::write(&path, config).unwrap();
    fixture.ack(Request::ConfigReload);

    let socket = fs::read_dir(&fixture.path)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("wayland-")
                && path.extension().is_none()
        })
        .unwrap();
    let log = File::create(fixture.path.join("chromium.log")).unwrap();
    let _browser = Document(
        Command::new(std::env::var_os("HALLEY_TEST_CHROMIUM").unwrap_or_else(|| "chromium".into()))
            .args([
                "--ozone-platform=wayland",
                "--no-first-run",
                "--disable-background-networking",
                "--password-store=basic",
                "--window-size=640,480",
                "--new-window",
            ])
            .arg(format!(
                "--user-data-dir={}",
                fixture.path.join("chromium-profile").display()
            ))
            .arg("data:text/html,%3Ctitle%3EHalley%20resize%20probe%3C/title%3E")
            .env("XDG_RUNTIME_DIR", &fixture.path)
            .env("WAYLAND_DISPLAY", socket)
            .env_remove("DISPLAY")
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap(),
    );
    let id = wait_for("isolated Chromium window", || {
        fixture
            .nodes()
            .into_iter()
            .find(|node| {
                node.app_id.as_deref() == Some("chromium")
                    && node.title.contains("Halley resize probe")
            })
            .map(|node| node.id)
    });
    place_at(&mut fixture, id, 90, 110);
    let [left, top, width, height] = rect(&input, id);
    let (x, y) = ((left + width + 18) as f64, (top + height + 18) as f64);
    assert_eq!(input.motion(x, y)["hover_cursor"], "se-resize");
    let press = input.button(272, true);
    assert_eq!(
        press["panning"], false,
        "the canvas swallowed Chromium's corner resize"
    );
    assert_eq!(press["resizing"], true);
    input.motion(x + 29.0, y + 22.0);
    input.button(272, false);
    wait_for("Chromium resized on both axes", || {
        let [_, _, w, h] = rect(&input, id);
        (w == width + 29 && h == height + 22).then_some(())
    });
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; Bearings overlap"]
fn resize_assist_yields_hover_and_click_to_a_bearings_chip() {
    let mut fixture = Fixture::with_two_outputs("animations:\n enabled false\nend\n");
    let input = Input::new(&fixture);
    let _first = native_window(&fixture);
    let first = fixture.node("surviving native window").id;
    let title = "Offscreen Bearings target";
    let _other = native_window_named(&fixture, title, "halley.bearings-target", [0; 4]);
    let other = fixture.node(title).id;
    let output_width = input.state()["primary_geometry"][2].as_i64().unwrap() as i32;
    place_at(&mut fixture, first, 90, 160);
    place_at(&mut fixture, other, output_width + 250, 160);
    fixture.ack(Request::Node(NodeRequest::Collapse {
        selector: Some(NodeSelector::Id(other)),
        output: None,
    }));
    assert_eq!(fixture.node(title).state, halley_ipc::NodeState::Node);
    fixture.ack(Request::Bearings(halley_ipc::BearingsRequest::Show));
    let chip = |state: &serde_json::Value| -> Option<[i64; 4]> {
        let chip = state["bearings"]
            .as_array()?
            .iter()
            .filter(|output| output["mix"].as_f64().unwrap() > 0.99)
            .flat_map(|output| output["chips"].as_array().unwrap())
            .find(|chip| chip["id"] == other)?;
        Some(std::array::from_fn(|i| chip["rect"][i].as_i64().unwrap()))
    };
    let [x, y, w, h] = wait_for("offscreen Bearings chip", || chip(&input.state()));
    let [_, _, width, height] = rect(&input, first);
    place_at(
        &mut fixture,
        first,
        (x + w / 2 - width - 7) as i32,
        (y + h / 2 - height / 2) as i32,
    );
    let (x, y) = wait_for("resize halo overlaps the chip", || {
        let state = input.state();
        let [x, y, w, h] = chip(&state)?;
        let [left, top, width, height] = presented_rect(window(&state, first)?)?;
        let (px, py) = (left + width + 7, top + height / 2);
        ((x..x + w).contains(&px) && (y..y + h).contains(&py)).then_some((px as f64, py as f64))
    });
    assert_ne!(input.motion(x, y)["hover_cursor"], "e-resize");
    let press = input.button(272, true);
    input.button(272, false);
    assert_eq!(press["resizing"], false);
    let restored = fixture.node(title);
    assert_ne!(restored.state, halley_ipc::NodeState::Node);
    assert!(restored.focused);
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; stationary reload"]
fn resize_assist_reload_clears_stationary_static_cursor() {
    let mut fixture = Fixture::with_two_outputs("animations:\n enabled false\nend\n");
    let input = Input::new(&fixture);
    let _client = native_window(&fixture);
    let id = fixture.node("surviving native window").id;
    let (x, y) = right_halo(&input, id);
    assert_eq!(input.motion(x, y)["hover_cursor"], "e-resize");

    let path = fixture.path.join("halley.rune");
    let mut config = fs::read_to_string(&path).unwrap();
    config.push_str("\ndecorations:\n resize-assist:\n  enabled false\n end\nend\n");
    fs::write(path, config).unwrap();
    fixture.ack(Request::ConfigReload);
    wait_for("resize assist disabled", || {
        match fixture.request(Request::ResizeAssist) {
            Response::ResizeAssist(info) => (!info.enabled).then_some(()),
            response => panic!("unexpected resize assist response: {response:?}"),
        }
    });
    assert_eq!(input.state()["hover_cursor"], serde_json::Value::Null);
    let press = input.button(272, true);
    input.button(272, false);
    assert_eq!(press["resizing"], false);
    assert_eq!(input.motion(x - 6.0, y)["hover_cursor"], "e-resize");
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; overlapping static and adaptive halos"]
fn resize_assist_expiry_reveals_other_static_cursor_without_motion() {
    let mut fixture =
        Fixture::with_two_outputs("animations:\n enabled false\nend\nfield:\n gap 0\nend\n");
    let input = Input::new(&fixture);
    let _first = native_window(&fixture);
    let first = fixture.node("surviving native window");
    let _other = native_window_named(&fixture, "Static corner", "halley.static-corner", [0; 4]);
    let other = fixture.node("Static corner").id;
    place_at(&mut fixture, first.id, 90, 160);
    place_at(
        &mut fixture,
        other,
        90 + first.width.round() as i32 + 19,
        289,
    );
    let [left, top, width, _] = rect(&input, first.id);
    let [other_left, other_top, _, _] = rect(&input, other);
    assert_eq!(other_left - left - width, 19);
    assert_eq!(other_top - top, 129);
    let (x, y) = ((left + width + 10) as f64, (top + 120) as f64);
    // Seven px from the first window's right side (adaptive only), six
    // beyond each side of the second's upper-left corner (static, farther).
    assert_eq!(input.motion(x, y)["hover_cursor"], "nw-resize");
    input.motion(x + 20.0, y);
    thread::sleep(Duration::from_millis(12));
    assert_eq!(input.motion(x, y)["hover_cursor"], "e-resize");
    thread::sleep(Duration::from_millis(240));
    assert_eq!(input.state()["hover_cursor"], "nw-resize");
    let press = input.button(272, true);
    input.button(272, false);
    assert_eq!(press["resizing"], true);
    assert_eq!(press["focused"], other);
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; stationary geometry refresh"]
fn resize_assist_stationary_cursor_clears_when_window_moves() {
    let mut fixture = Fixture::with_two_outputs("animations:\n enabled false\nend\n");
    let input = Input::new(&fixture);
    let _client = native_window(&fixture);
    let id = fixture.node("surviving native window").id;
    place_at(&mut fixture, id, 90, 160);
    let (x, y) = right_halo(&input, id);
    assert_eq!(input.motion(x, y)["hover_cursor"], "e-resize");
    place_at(&mut fixture, id, 110, 390);
    wait_for("stationary cursor clears after target moves", || {
        input.state()["hover_cursor"].is_null().then_some(())
    });
    assert_eq!(input.button(272, true)["resizing"], false);
    input.button(272, false);
}

#[test]
#[ignore = "requires Wayland, XWayland and HALLEY_TEST_WINIT_SERVER; stationary dwell"]
fn resize_assist_waiting_at_an_edge_earns_extra_reach() {
    let mut fixture = Fixture::with_two_outputs(
        "animations:\n enabled false\nend\ndecorations:\n resize-assist:\n  velocity-px 0\n end\nend\n",
    );
    let input = Input::new(&fixture);
    let (mut queue, mut client) = native_window(&fixture);
    client.resize_for_configures = true;
    let id = fixture.node("surviving native window").id;
    place_at(&mut fixture, id, 90, 160);
    let [left, top, width, height] = rect(&input, id);
    // The default 3 px frame ends 10 px from this pointer. Static padding
    // is 6 px, velocity is off, and no movement happens during the pause.
    let (x, y) = ((left + width + 13) as f64, (top + height / 2) as f64);
    assert!(input.motion(x, y)["hover_cursor"].is_null());
    thread::sleep(Duration::from_millis(250));
    assert!(
        input.state()["hover_cursor"].is_null(),
        "the dwell must not arm early"
    );
    wait_for("stationary near miss becomes a resize target", || {
        (input.state()["hover_cursor"] == "e-resize").then_some(())
    });
    let path = fixture.path.join("halley.rune");
    let config = fs::read_to_string(&path).unwrap();
    for dwell_ms in [0, 500] {
        fs::write(
            &path,
            config.replace(
                "  velocity-px 0\n",
                &format!("  velocity-px 0\n  dwell-ms {dwell_ms}\n"),
            ),
        )
        .unwrap();
        wait_for("live dwell timing changes", || {
            matches!(fixture.request(Request::ResizeAssistV2), Response::ResizeAssistV2(_, ms) if ms == dwell_ms).then_some(())
        });
        assert!(
            input.state()["hover_cursor"].is_null(),
            "reload invalidates the old pause"
        );
        input.motion(x + 28.0, y);
        assert!(input.motion(x, y)["hover_cursor"].is_null());
        if dwell_ms == 0 {
            thread::sleep(Duration::from_millis(1100));
            assert!(input.state()["hover_cursor"].is_null());
            assert_eq!(input.button(272, true)["resizing"], false);
            input.button(272, false);
        } else {
            wait_for("500 ms pause enables the target", || {
                (input.state()["hover_cursor"] == "e-resize").then_some(())
            });
        }
    }
    assert!(input.motion(x + 28.0, y)["hover_cursor"].is_null());
    assert!(
        input.motion(x, y)["hover_cursor"].is_null(),
        "leaving must reset the dwell"
    );
    wait_for("resize dwell rearms after returning", || {
        (input.state()["hover_cursor"] == "e-resize").then_some(())
    });
    assert_eq!(input.button(272, true)["resizing"], true);
    input.motion(x + 23.0, y);
    input.button(272, false);
    wait_for("dwell drag reaches a Wayland client", || {
        queue.roundtrip(&mut client).unwrap();
        (client.configured_size == (width as i32 + 23, height as i32)).then_some(())
    });
}
