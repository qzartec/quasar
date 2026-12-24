//! Comprehensive headless UI tests for `troy-ui` (safe for `--test-threads 20`).

use std::path::PathBuf;
use std::sync::Arc;

use egui::{
    vec2, Context, DroppedFile, Event, Key, Modifiers as EguiMods, PointerButton, Pos2, RawInput,
    Rect,
};
use egui_kittest::Harness;
use troy_model::{
    DiskInfo, DriveMediaType, GaugeLevel, MotionPreset, NodeFlags, NodeId, Rgba8, ScanProgress,
    ScanTree, SizeUnit, SourceKind, ThemeMode, ThemePalette,
};
use troy_platform::{
    DeletionService, MockFileManagerBridge, MockMotionPreferencesProvider, MockPreviewProvider,
    MockSystemPathsPolicy, MockTrashProvider, MockVolumeMonitor, PreviewContent, PreviewKind,
};
use troy_state::{KeyCode, RepaintSchedule, ToastMessage, UiStateKind};
use troy_sunburst::Point2;
use troy_ui::{
    apply_theme, crate_name, extract_shortcuts, gauge_color, map_egui_key, paint_ambient_glow,
    paint_card_frame, resolve_palette, scale_alpha, show_overview, show_quick_preview, show_scanning,
    show_sidebar, show_toast_and_error, show_toolbar, theme_hash, to_color32, ChromeAction,
    CollectorAction, OverviewAction, ScanningAction, SidebarAction, SunburstAction,
    SunburstRenderer, TroyUiApp, UiServices,
};

#[derive(Debug)]
struct TestDroppedFile(PathBuf);

impl DroppedFile for TestDroppedFile {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }
}

#[test]
fn sidebar_row_and_check_toggle_but_arrow_navigates() {
    use egui_kittest::kittest::Queryable;
    let mut app = make_app(MotionPreset::Reduced);
    let (tree, folder, _, _, _) = build_rich_tree(false);
    let row = format!(
        "Videos, {}",
        troy_model::format_size(
            tree.node(folder).unwrap().allocated_bytes,
            app.state.size_unit
        )
    );
    app.state.complete_scan_with_tree(1, tree);
    let mut harness = Harness::new_ui_state(
        |ui, app: &mut TroyUiApp| {
            app.render_ui(ui, 0.016);
        },
        app,
    );
    harness.set_size(vec2(1280., 800.));
    harness.run();
    let initial = harness.state().sunburst.base_mesh_builds();
    harness.get_by_label(&row).click();
    harness.run();
    assert!(harness.state().state.collector.contains_node(folder));
    assert!(!harness.state().state.collector.is_countdown_active());
    assert_eq!(harness.state().state.current_root, NodeId::ROOT);
    assert!(harness.state().sunburst.base_mesh_builds() > initial);
    harness.get_by_label("Remove from Collector Videos").click();
    harness.run();
    assert!(harness.state().state.collector.is_empty());
    harness.get_by_label("Mark for deletion Videos").click();
    harness.run();
    assert!(harness.state().state.collector.contains_node(folder));
    harness.get_by_label(&row).click();
    harness.run();
    assert!(harness.state().state.collector.is_empty());
    harness.get_by_label("Open Videos").click();
    harness.run();
    assert_eq!(harness.state().state.current_root, folder);
    assert!(harness.state().state.collector.is_empty());
}

fn mouse(app: &mut TroyUiApp, ctx: &Context, pos: Pos2, button: Option<bool>, mods: EguiMods) {
    let mut input = raw_input_sized(1280., 800., 1.);
    input.events.push(Event::ModifiersChanged(mods));
    input.events.push(Event::PointerMoved(pos));
    if let Some(pressed) = button {
        input.events.push(Event::PointerButton {
            pos,
            pressed,
            modifiers: mods,
            button: PointerButton::Primary,
        });
    }
    step(app, ctx, input, 0.016);
}

#[test]
fn legend_highlights_without_staging_or_navigation() {
    let ctx = Context::default();
    let mut app = make_app(MotionPreset::Reduced);
    let (tree, folder, _, _, _) = build_rich_tree(false);
    app.state.complete_scan_with_tree(1, tree);
    app.state
        .stage_node_to_collector(folder, app.services.policy.as_ref(), None)
        .unwrap();
    for _ in 0..3 {
        step(&mut app, &ctx, raw_input_sized(1280., 800., 1.), 0.016);
    }
    let builds = app.sunburst.base_mesh_builds();
    for y in [93., 151., 200.] {
        let overlays = app.sunburst.overlay_draws();
        let pos = Pos2::new(60., y);
        mouse(&mut app, &ctx, pos, None, EguiMods::NONE);
        assert!(app.sunburst.overlay_draws() > overlays);
        mouse(&mut app, &ctx, pos, Some(true), EguiMods::CTRL);
        mouse(&mut app, &ctx, pos, Some(false), EguiMods::CTRL);
        assert_eq!(app.state.current_root, NodeId::ROOT);
        assert_eq!(app.state.collector.entries().len(), 1);
        assert!(app.state.collector.contains_node(folder));
        assert!(!app.state.collector.is_countdown_active());
        assert_eq!(app.sunburst.base_mesh_builds(), builds);
    }
}

#[test]
fn multi_select_clicks_and_drag_apply_to_rows_and_rings() {
    for rows in [false, true] {
        let ctx = Context::default();
        let mut app = make_app(MotionPreset::Reduced);
        let mut tree = ScanTree::new("C:\\Data", SourceKind::LocalVolume);
        let nodes: Vec<_> = (0..8)
            .map(|i| {
                tree.add_child(NodeId::ROOT, &format!("dir{i}"), NodeFlags::DIR, 100, 100)
                    .unwrap()
            })
            .collect();
        for &id in &nodes {
            tree.add_child(id, "leaf", NodeFlags::FILE, 100, 100)
                .unwrap();
        }
        tree.recompute_aggregates();
        app.state.complete_scan_with_tree(1, tree);
        for _ in 0..3 {
            step(&mut app, &ctx, raw_input_sized(1280., 800., 1.), 0.016);
        }
        let layout = app.sunburst.layout_cache.cached_layout().unwrap().clone();
        let pos = |index: usize| {
            if rows {
                return Pos2::new(1060., 149. + 47. * index as f32);
            }
            let p = layout
                .sectors
                .iter()
                .find(|sec| sec.node_id == Some(nodes[index]))
                .unwrap()
                .centroid(layout.center);
            Pos2::new(p.x, p.y)
        };
        let click = |app: &mut TroyUiApp, i, mods| {
            mouse(app, &ctx, pos(i), Some(true), mods);
            mouse(app, &ctx, pos(i), Some(false), mods);
        };
        let check = |app: &TroyUiApp, expected: &[usize]| {
            let actual: Vec<_> = nodes
                .iter()
                .enumerate()
                .filter_map(|(i, &id)| app.state.collector.contains_node(id).then_some(i))
                .collect();
            assert_eq!(actual, expected, "rows={rows}");
            assert_eq!(app.state.current_root, NodeId::ROOT);
            assert!(!app.state.collector.is_countdown_active());
        };
        click(&mut app, 0, EguiMods::CTRL);
        check(&app, &[0]);
        click(&mut app, 3, EguiMods::SHIFT);
        check(&app, &[0, 1, 2, 3]);
        click(&mut app, 2, EguiMods::CTRL);
        check(&app, &[0, 1, 3]);
        let drag = |app: &mut TroyUiApp, a, b, cancel| {
            mouse(app, &ctx, pos(a), Some(true), EguiMods::NONE);
            mouse(app, &ctx, pos(b), None, EguiMods::NONE);
            if cancel {
                let mut input = raw_input_sized(1280., 800., 1.);
                input.events.push(key_event(Key::Escape, EguiMods::NONE));
                step(app, &ctx, input, 0.016);
            }
            mouse(app, &ctx, pos(b), Some(false), EguiMods::NONE);
        };
        drag(&mut app, 3, 0, true);
        check(&app, &[0, 1, 3]);
        drag(&mut app, 3, 0, false);
        check(&app, &[]);
        drag(&mut app, 2, 4, false);
        check(&app, &[2, 3, 4]);
        if !rows {
            drag(&mut app, 7, 1, false);
            check(&app, &[0, 1, 2, 3, 4, 7]);
            drag(&mut app, 0, 6, false);
            check(&app, &[1, 2, 3, 4]);
        }
    }
}

#[test]
fn overview_animation_stops_and_respects_reduced_motion() {
    for preset in [
        MotionPreset::FullMotion,
        MotionPreset::Eco,
        MotionPreset::Reduced,
    ] {
        let mut app = make_app(preset);
        let ctx = Context::default();
        let render =
            |app: &mut TroyUiApp| step(app, &ctx, raw_input_sized(960.0, 640.0, 1.0), 1.0 / 60.0).1;
        let first = render(&mut app);
        if preset == MotionPreset::Reduced {
            assert_eq!(first, RepaintSchedule::None);
        } else {
            assert_eq!(first, RepaintSchedule::Immediate);
        }
        for _ in 0..60 {
            render(&mut app);
        }
        assert_eq!(render(&mut app), RepaintSchedule::None);
    }
}

#[test]
fn unfolding_and_zoom_reuse_layout_and_stop_rebuilding_the_mesh() {
    let mut app = make_app(MotionPreset::FullMotion);
    let ctx = Context::default();
    let (tree, folder, _, _, _) = build_rich_tree(false);
    app.state.complete_scan_with_tree(1, tree);
    let render =
        |app: &mut TroyUiApp| step(app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 1.0 / 60.0).1;
    for zoom in [false, true] {
        if zoom {
            assert!(app.state.drill_down(folder, Some((0.1, 0.9, 80.0, 130.0))));
        }
        render(&mut app);
        render(&mut app);
        let misses = app.sunburst.layout_cache.misses();
        let builds = app.sunburst.base_mesh_builds();
        for _ in 0..12 {
            render(&mut app);
        }
        assert_eq!(app.sunburst.layout_cache.misses(), misses);
        assert!(app.sunburst.base_mesh_builds() > builds);
        for _ in 0..100 {
            render(&mut app);
        }
        let settled = app.sunburst.base_mesh_builds();
        assert_eq!(render(&mut app), RepaintSchedule::None);
        assert_eq!(app.sunburst.base_mesh_builds(), settled);
    }
}

fn mock_volumes() -> Vec<DiskInfo> {
    vec![
        DiskInfo {
            id: "data".into(),
            name: "Data".into(),
            mount_path: PathBuf::from("D:\\"),
            source_kind: SourceKind::LocalVolume,
            media_type: DriveMediaType::Hdd,
            total_bytes: 2_000_000_000_000,
            used_bytes: 1_850_000_000_000,
            available_bytes: 150_000_000_000,
            purgeable_bytes: 20_000_000_000,
            is_system: false,
            is_removable: false,
            is_starred: false,
            filesystem: "NTFS".into(),
        },
        DiskInfo {
            id: "sys".into(),
            name: "System".into(),
            mount_path: PathBuf::from("C:\\"),
            source_kind: SourceKind::LocalVolume,
            media_type: DriveMediaType::Ssd,
            total_bytes: 500_000_000_000,
            used_bytes: 200_000_000_000,
            available_bytes: 300_000_000_000,
            purgeable_bytes: 35_000_000_000,
            is_system: true,
            is_removable: false,
            is_starred: false,
            filesystem: "NTFS".into(),
        },
        DiskInfo {
            id: "cloud".into(),
            name: "Google Drive".into(),
            mount_path: PathBuf::from("gdrive://me"),
            source_kind: SourceKind::CloudRemote,
            media_type: DriveMediaType::Cloud,
            total_bytes: 100_000_000_000,
            used_bytes: 60_000_000_000,
            available_bytes: 40_000_000_000,
            purgeable_bytes: 0,
            is_system: false,
            is_removable: false,
            is_starred: false,
            filesystem: "cloud".into(),
        },
    ]
}

fn make_app(preset: MotionPreset) -> TroyUiApp {
    let volumes = MockVolumeMonitor::new(mock_volumes());
    let policy = MockSystemPathsPolicy::new(vec![PathBuf::from("C:\\Windows")]);
    let trash = MockTrashProvider::new();
    let fm = MockFileManagerBridge::new();
    let preview = MockPreviewProvider::with_content(PreviewContent {
        path: PathBuf::from("C:\\Data\\installer.iso"),
        title: "installer.iso".into(),
        size_bytes: 400_000_000,
        mime_hint: "application/octet-stream".into(),
        kind: PreviewKind::MetadataOnly,
    });
    let motion = MockMotionPreferencesProvider::new(
        preset == MotionPreset::Reduced,
        preset == MotionPreset::Eco,
    );

    TroyUiApp::with_preset(
        UiServices {
            policy: std::sync::Arc::new(policy),
            deletion: DeletionService::new(),
            trash: std::sync::Arc::new(trash),
            volumes: Box::new(volumes),
            file_manager: Box::new(fm),
            preview: Box::new(preview),
            motion_prefs: Box::new(motion),
        },
        preset,
    )
}

fn build_rich_tree(is_admin: bool) -> (ScanTree, NodeId, NodeId, NodeId, NodeId) {
    let mut tree = ScanTree::new("C:\\Data", SourceKind::LocalVolume);
    tree.is_admin = is_admin;

    let videos = tree
        .add_child(NodeId::ROOT, "Videos", NodeFlags::DIR, 0, 0)
        .unwrap();
    let _clip = tree
        .add_child(
            videos,
            "clip.mp4",
            NodeFlags::FILE,
            800_000_000,
            800_000_000,
        )
        .unwrap();
    let _sub = tree
        .add_child(videos, "archive", NodeFlags::DIR, 200_000_000, 200_000_000)
        .unwrap();

    let big_file = tree
        .add_child(
            NodeId::ROOT,
            "installer.iso",
            NodeFlags::FILE,
            400_000_000,
            400_000_000,
        )
        .unwrap();

    let mut hl_primary_flags = NodeFlags::FILE;
    hl_primary_flags.insert(NodeFlags::HARDLINK_PRIMARY);
    let _hl1 = tree
        .add_child(
            NodeId::ROOT,
            "hard_primary.bin",
            hl_primary_flags,
            100_000_000,
            100_000_000,
        )
        .unwrap();

    let mut hl_sec_flags = NodeFlags::FILE;
    hl_sec_flags.insert(NodeFlags::HARDLINK_SECONDARY);
    let _hl2 = tree
        .add_child(NodeId::ROOT, "hard_secondary.bin", hl_sec_flags, 0, 0)
        .unwrap();

    let mut sym_flags = NodeFlags::FILE;
    sym_flags.insert(NodeFlags::SYMLINK);
    let _sym = tree
        .add_child(NodeId::ROOT, "shortcut.lnk", sym_flags, 0, 0)
        .unwrap();

    let restricted = tree
        .add_child(
            NodeId::ROOT,
            "SystemRestricted",
            NodeFlags::RESTRICTED,
            50_000_000,
            50_000_000,
        )
        .unwrap();

    let hidden = tree
        .add_child(
            NodeId::ROOT,
            "HiddenSpace",
            NodeFlags::HIDDEN_SPACE,
            40_000_000,
            40_000_000,
        )
        .unwrap();

    // Add 4 tiny files to trigger `…smaller objects…` grouping.
    for i in 0..4 {
        let _ = tree.add_child(
            NodeId::ROOT,
            &format!("tiny_{i}.txt"),
            NodeFlags::FILE,
            1_000,
            1_000,
        );
    }

    let _empty_dir = tree
        .add_child(NodeId::ROOT, "EmptySub", NodeFlags::DIR, 0, 0)
        .unwrap();

    tree.recompute_aggregates();
    (tree, videos, big_file, restricted, hidden)
}

fn step(
    app: &mut TroyUiApp,
    ctx: &Context,
    input: RawInput,
    dt_sec: f32,
) -> (egui::FullOutput, RepaintSchedule) {
    let (mut output, sched) = app.render_frame(ctx, input, dt_sec);
    output.textures_delta.clear();
    (output, sched)
}

fn raw_input_sized(width: f32, height: f32, ppp: f32) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
        viewport_id: egui::ViewportId::ROOT,
        focused: true,
        viewports: std::iter::once((
            egui::ViewportId::ROOT,
            egui::ViewportInfo {
                native_pixels_per_point: Some(ppp),
                ..Default::default()
            },
        ))
        .collect(),
        ..Default::default()
    }
}

fn key_event(key: Key, modifiers: EguiMods) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn native_window_icon_decodes_with_transparent_corners() {
    let icon = troy_ui::theme::window_icon();
    assert_eq!((icon.width, icon.height), (128, 128));
    assert_eq!(icon.rgba.len(), 128 * 128 * 4);
    assert!(icon.rgba[3] < 8);
    assert!(icon.rgba[(64 * 128 + 64) * 4 + 3] > 245);
}

#[test]
fn crate_name_and_theme_helpers_work() {
    assert_eq!(crate_name(), "troy-ui");

    let dark = resolve_palette(ThemeMode::Dark, false, false);
    assert!(dark.is_dark && !dark.is_admin);
    assert_eq!(dark.canvas, Rgba8::from_hex(0x0B0D12));

    let light = resolve_palette(ThemeMode::Light, false, true);
    assert!(!light.is_dark && !light.is_admin);
    assert_eq!(light.canvas, Rgba8::from_hex(0xF4F6FA));

    let sys_dark = resolve_palette(ThemeMode::System, false, true);
    assert!(sys_dark.is_dark);

    let sys_light = resolve_palette(ThemeMode::System, false, false);
    assert!(!sys_light.is_dark);

    let admin_dark = resolve_palette(ThemeMode::Dark, true, true);
    assert!(admin_dark.is_admin && admin_dark.is_dark);
    let admin_light = resolve_palette(ThemeMode::Light, true, false);
    assert!(admin_light.is_admin && !admin_light.is_dark);

    assert_ne!(theme_hash(&dark), theme_hash(&light));
    assert_ne!(theme_hash(&dark), theme_hash(&admin_dark));

    let c = to_color32(dark.accent_primary);
    assert_eq!(scale_alpha(c, 0.5).a(), 128);
    assert_eq!(scale_alpha(c, 0.0).a(), 0);

    for level in [
        GaugeLevel::Green,
        GaugeLevel::Yellow,
        GaugeLevel::Orange,
        GaugeLevel::Red,
    ] {
        let _ = gauge_color(level, &dark);
        let _ = gauge_color(level, &light);
    }

    let ctx = Context::default();
    let mut out = ctx.run_ui(raw_input_sized(1024.0, 700.0, 1.0), |ui| {
        apply_theme(ui.ctx(), &dark);
        let painter = ui.painter();
        paint_card_frame(
            painter,
            Rect::from_min_size(Pos2::ZERO, vec2(100.0, 40.0)),
            &dark,
            None,
        );
        paint_card_frame(
            painter,
            Rect::from_min_size(Pos2::new(0.0, 50.0), vec2(100.0, 40.0)),
            &light,
            Some(to_color32(light.accent_primary)),
        );
        paint_ambient_glow(painter, Pos2::new(200.0, 200.0), 120.0, scale_alpha(c, 0.2));
        // Early-exit guards
        paint_ambient_glow(painter, Pos2::ZERO, 0.0, c);
        paint_ambient_glow(painter, Pos2::ZERO, 100.0, egui::Color32::TRANSPARENT);
    });
    out.textures_delta.clear();
}

#[test]
fn renders_all_18_ui_states_and_4_themes() {
    let ctx = Context::default();

    for theme_mode in [ThemeMode::Dark, ThemeMode::Light, ThemeMode::System] {
        let mut app = make_app(MotionPreset::FullMotion);
        app.state.theme_mode = theme_mode;
        app.state.star_folder(PathBuf::from("C:\\Projects"));
        app.state.alt_purgeable_held = true;

        for kind in UiStateKind::all() {
            app.state.clear_error();
            app.state.close_quick_preview();
            app.state.collector.clear();
            app.state.active_scans.clear();
            app.state.toast = None;

            match kind {
                UiStateKind::OverviewIdle => {
                    app.state.return_to_overview();
                }
                UiStateKind::Scanning => {
                    app.state.return_to_overview();
                    let s1 = app.state.start_scan("C:\\", "System", false, 0.0, false);
                    let _s2 = app.state.start_scan("D:\\", "Data", true, 0.0, true);
                    app.state
                        .on_scan_event(troy_model::ScanStreamEvent::Progress {
                            request_id: s1,
                            progress: ScanProgress {
                                scanned_files: 12_500,
                                scanned_dirs: 420,
                                allocated_bytes: 95_000_000_000,
                                logical_bytes: 96_000_000_000,
                                files_per_sec: 42_000.0,
                                restricted_count: 1,
                                current_path: "C:\\Users\\demo".into(),
                                ..ScanProgress::default()
                            },
                        });
                }
                UiStateKind::BlossomTransition => {
                    let (tree, _, _, _, _) = build_rich_tree(false);
                    app.state.complete_scan_with_tree(1, tree);
                }
                UiStateKind::DiskMapNormal => {
                    let (tree, _, _, _, _) = build_rich_tree(false);
                    app.state.complete_scan_with_tree(1, tree);
                    app.state.clock.set_preset(MotionPreset::Reduced);
                    let _ = app.state.tick(0.5);
                    app.state.clock.set_preset(MotionPreset::FullMotion);
                }
                UiStateKind::DiskMapAdmin => {
                    let (tree, _, _, _, _) = build_rich_tree(true);
                    app.state.complete_scan_with_tree(1, tree);
                }
                UiStateKind::EmptyFolder => {
                    let mut tree = ScanTree::new("C:\\Empty", SourceKind::Folder);
                    tree.recompute_aggregates();
                    app.state.complete_scan_with_tree(1, tree);
                }
                UiStateKind::PermissionDeniedRestricted => {
                    let (tree, _, _, restricted, _) = build_rich_tree(false);
                    app.state.complete_scan_with_tree(1, tree);
                    app.state.drill_down(restricted, None);
                }
                UiStateKind::HiddenSpaceView => {
                    let (tree, _, _, _, hidden) = build_rich_tree(false);
                    app.state.complete_scan_with_tree(1, tree);
                    app.state.drill_down(hidden, None);
                }
                UiStateKind::SmallerObjectsExpanded => {
                    let (tree, _, _, _, _) = build_rich_tree(false);
                    app.state.complete_scan_with_tree(1, tree);
                    app.state.expand_smaller_objects();
                }
                UiStateKind::CollectorStaged => {
                    let (tree, _, big_file, _, _) = build_rich_tree(false);
                    app.state.complete_scan_with_tree(1, tree);
                    let _ = app.state.stage_node_to_collector(
                        big_file,
                        app.services.policy.as_ref(),
                        None,
                    );
                }
                UiStateKind::CollectorExpanded => {
                    let (tree, _, big_file, _, _) = build_rich_tree(false);
                    app.state.complete_scan_with_tree(1, tree);
                    let _ = app.state.stage_node_to_collector(
                        big_file,
                        app.services.policy.as_ref(),
                        None,
                    );
                    app.state.collector.set_expanded(true);
                }
                UiStateKind::CollectorRejectedDrop => {
                    let (tree, _, _, _, _) = build_rich_tree(false);
                    app.state.complete_scan_with_tree(1, tree);
                    let _ = app.state.collector.reject_smaller_objects_group();
                }
                UiStateKind::DeletingCountdown => {
                    let (tree, _, big_file, _, _) = build_rich_tree(false);
                    app.state.complete_scan_with_tree(1, tree);
                    let _ = app.state.stage_node_to_collector(
                        big_file,
                        app.services.policy.as_ref(),
                        None,
                    );
                    assert!(app.state.collector.start_delete_countdown());
                }
                UiStateKind::DeleteCancelled => {
                    let (tree, _, big_file, _, _) = build_rich_tree(false);
                    app.state.complete_scan_with_tree(1, tree);
                    let _ = app.state.stage_node_to_collector(
                        big_file,
                        app.services.policy.as_ref(),
                        None,
                    );
                    let _ = app.state.collector.start_delete_countdown();
                    let _ = app.state.collector.cancel_delete();
                    app.state
                        .set_toast(ToastMessage::info("Deletion cancelled"));
                }
                UiStateKind::DeletingInProgress | UiStateKind::PostDeleteRefresh => {
                    let (tree, _, big_file, _, _) = build_rich_tree(false);
                    app.state.complete_scan_with_tree(1, tree);
                    app.state.clock.motion.spawn_collapse(big_file, 0.2, 0.4, 0);
                }
                UiStateKind::QuickPreviewOpen => {
                    let (tree, _, _, _, _) = build_rich_tree(false);
                    app.state.complete_scan_with_tree(1, tree);
                    app.state.preview = Some(PreviewContent {
                        path: PathBuf::from("C:\\Data\\readme.txt"),
                        title: "readme.txt".into(),
                        size_bytes: 1234,
                        mime_hint: "text/plain".into(),
                        kind: PreviewKind::TextSnippet("Hello Troy Disk Auditor!".into()),
                    });
                }
                UiStateKind::ErrorBanner => {
                    app.state.last_error = Some("Simulated disk error".into());
                    app.state.set_toast(ToastMessage::error("Something failed"));
                }
            }

            let (output, _sched) = step(
                &mut app,
                &ctx,
                raw_input_sized(1280.0, 800.0, 1.0),
                1.0 / 60.0,
            );
            assert!(
                !output.shapes.is_empty(),
                "state {kind:?} produced no shapes"
            );
        }
    }
}

#[test]
fn quick_preview_image_and_metadata_variants_render() {
    let ctx = Context::default();
    let mut app = make_app(MotionPreset::Reduced);
    let (tree, _, _, _, _) = build_rich_tree(false);
    app.state.complete_scan_with_tree(1, tree);

    for kind in [
        PreviewKind::ImageInfo {
            width: 1920,
            height: 1080,
            format: "PNG".into(),
        },
        PreviewKind::MetadataOnly,
    ] {
        app.state.preview = Some(PreviewContent {
            path: PathBuf::from("C:\\Data\\sample.bin"),
            title: "sample.bin".into(),
            size_bytes: 4096,
            mime_hint: "application/octet-stream".into(),
            kind,
        });
        let (output, _) = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);
        assert!(!output.shapes.is_empty());
    }
}

#[test]
fn resolutions_dpi_and_motion_presets_matrix() {
    let resolutions = [(1024.0, 700.0), (1280.0, 800.0), (1920.0, 1080.0)];
    let dpis = [1.0, 1.5, 2.0];
    let presets = [
        MotionPreset::FullMotion,
        MotionPreset::Eco,
        MotionPreset::Reduced,
    ];

    for preset in presets {
        for &(w, h) in &resolutions {
            for &ppp in &dpis {
                let ctx = Context::default();
                let mut app = make_app(preset);
                let (tree, _, _, _, _) = build_rich_tree(false);
                app.state.complete_scan_with_tree(1, tree);
                let (output, _) = step(&mut app, &ctx, raw_input_sized(w, h, ppp), 0.016);
                let clipped = ctx.tessellate(output.shapes, ppp);
                assert!(!clipped.is_empty());
            }
        }
    }
}

#[test]
fn zero_idle_repaint_after_animations_settle() {
    let ctx = Context::default();
    let mut app = make_app(MotionPreset::FullMotion);
    let (tree, _, _, _, _) = build_rich_tree(false);
    app.state.complete_scan_with_tree(1, tree);

    // Blossom animation starts active.
    let (_, sched_start) = step(
        &mut app,
        &ctx,
        raw_input_sized(1280.0, 800.0, 1.0),
        1.0 / 60.0,
    );
    assert_ne!(sched_start, RepaintSchedule::None);

    // Step until fully settled.
    let mut last = sched_start;
    for _ in 0..240 {
        let (_, sched) = step(
            &mut app,
            &ctx,
            raw_input_sized(1280.0, 800.0, 1.0),
            1.0 / 60.0,
        );
        last = sched;
        if last == RepaintSchedule::None {
            break;
        }
    }
    assert_eq!(last, RepaintSchedule::None);
}

#[test]
fn sunburst_base_mesh_cache_hits_during_hover_and_rebuilds_on_resize() {
    let ctx = Context::default();
    let mut app = make_app(MotionPreset::Reduced);
    let (tree, videos, big_file, _, _) = build_rich_tree(false);
    app.state.complete_scan_with_tree(1, tree);

    // Warm up 2 frames so egui Panel heights stabilize, then hover MUST hit cache.
    let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);
    let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);
    let builds_before = app.sunburst.base_mesh_builds();
    let overlays_before = app.sunburst.overlay_draws();

    // Hovering different nodes MUST reuse the cached base mesh!
    app.state.hover_node(Some(videos));
    let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);
    app.state.hover_node(Some(big_file));
    let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);
    assert_eq!(app.sunburst.base_mesh_builds(), builds_before);
    assert_eq!(app.sunburst.overlay_draws(), overlays_before + 2);

    // Resizing viewport forces a base mesh rebuild.
    let _ = step(&mut app, &ctx, raw_input_sized(1400.0, 900.0, 1.0), 0.016);
    assert_eq!(app.sunburst.base_mesh_builds(), builds_before + 1);
}

#[test]
fn keyboard_shortcuts_and_drop_files_dispatch_correctly() {
    assert_eq!(map_egui_key(Key::Enter), Some(KeyCode::Enter));
    assert_eq!(map_egui_key(Key::Backspace), Some(KeyCode::Backspace));
    assert_eq!(map_egui_key(Key::Escape), Some(KeyCode::Escape));
    assert_eq!(map_egui_key(Key::Space), Some(KeyCode::Space));
    assert_eq!(map_egui_key(Key::Delete), Some(KeyCode::Delete));
    assert_eq!(map_egui_key(Key::ArrowUp), Some(KeyCode::Up));
    assert_eq!(map_egui_key(Key::ArrowDown), Some(KeyCode::Down));
    assert_eq!(map_egui_key(Key::ArrowLeft), Some(KeyCode::Left));
    assert_eq!(map_egui_key(Key::ArrowRight), Some(KeyCode::Right));
    assert_eq!(map_egui_key(Key::PageUp), Some(KeyCode::PageUp));
    assert_eq!(map_egui_key(Key::PageDown), Some(KeyCode::PageDown));
    assert_eq!(map_egui_key(Key::Home), Some(KeyCode::Home));
    assert_eq!(map_egui_key(Key::End), Some(KeyCode::End));
    assert_eq!(map_egui_key(Key::F5), Some(KeyCode::F5));
    assert_eq!(map_egui_key(Key::D), Some(KeyCode::Char('d')));
    assert_eq!(map_egui_key(Key::R), Some(KeyCode::Char('r')));
    assert_eq!(map_egui_key(Key::H), Some(KeyCode::Char('h')));
    assert_eq!(map_egui_key(Key::O), Some(KeyCode::Char('o')));
    assert_eq!(map_egui_key(Key::Z), None);

    let ctx = Context::default();
    let mut app = make_app(MotionPreset::Reduced);
    let mut scan_calls = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let calls_ref = std::sync::Arc::clone(&scan_calls);
    app.on_scan_request = Some(Box::new(move |_p, _l, _a, _h| {
        *calls_ref.lock().unwrap() += 1;
    }));

    // Drop a folder on Overview -> triggers on_scan_request.
    let mut input = raw_input_sized(1280.0, 800.0, 1.0);
    input
        .dropped_files
        .push(Arc::new(TestDroppedFile(PathBuf::from("C:\\Dropped"))));
    let _ = step(&mut app, &ctx, input, 0.016);
    assert_eq!(*scan_calls.lock().unwrap(), 1);

    // Load tree and exercise shortcuts via InputState.
    let (tree, _, big_file, _, _) = build_rich_tree(false);
    app.state.complete_scan_with_tree(1, tree);
    app.state.select_node(Some(big_file));

    let mut inp = raw_input_sized(1280.0, 800.0, 1.0);
    inp.events.push(key_event(Key::Space, EguiMods::NONE));
    inp.events.push(key_event(Key::Enter, EguiMods::CTRL));
    inp.events.push(key_event(Key::Delete, EguiMods::NONE));
    let _ = step(&mut app, &ctx, inp, 0.016);
    let mut inp_r = raw_input_sized(1280.0, 800.0, 1.0);
    inp_r.events.push(key_event(Key::R, EguiMods::CTRL));
    let _ = step(&mut app, &ctx, inp_r, 0.016);
    assert_eq!(
        *scan_calls.lock().unwrap(),
        2,
        "Ctrl+R should trigger RescanCurrent"
    );
    let mut inp_rel = raw_input_sized(1280.0, 800.0, 1.0);
    inp_rel.events.push(Event::Key {
        key: Key::R,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: EguiMods::NONE,
    });
    let _ = step(&mut app, &ctx, inp_rel, 0.016);
    let mut inp_sr = raw_input_sized(1280.0, 800.0, 1.0);
    inp_sr
        .events
        .push(key_event(Key::R, EguiMods::CTRL | EguiMods::SHIFT));
    let _ = step(&mut app, &ctx, inp_sr, 0.016);
    assert_eq!(app.state.collector.entries().len(), 1);
    assert_eq!(
        *scan_calls.lock().unwrap(),
        3,
        "Ctrl+Shift+R should trigger RescanAll"
    );

    // Verify extract_shortcuts directly too.
    let mut out = ctx.run_ui(raw_input_sized(800.0, 600.0, 1.0), |ui| {
        let extracted = ui.ctx().input(extract_shortcuts);
        assert!(extracted.is_empty());
    });
    out.textures_delta.clear();
    let _ = &mut scan_calls;
}

#[test]
fn orbital_fuse_expiry_triggers_deletion() {
    let ctx = Context::default();
    let mut app = make_app(MotionPreset::Reduced);
    let (tree, _, big_file, _, _) = build_rich_tree(false);
    app.state.complete_scan_with_tree(1, tree);
    let _ = app
        .state
        .stage_node_to_collector(big_file, app.services.policy.as_ref(), None);
    assert!(app.state.collector.start_delete_countdown());

    // Advance past 10.0 seconds -> enqueues async staged deletion safely without panicking.
    let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 10.5);
    assert!(!app.state.collector.is_countdown_active());
}

#[test]
fn empty_overview_and_kittest_harness_smoke() {
    let mut app = make_app(MotionPreset::Reduced);
    app.state.volumes.clear();
    let mut harness = Harness::new_ui(move |ui| {
        let _ = app.render_ui(ui, 0.016);
    });
    harness.set_size(vec2(1280.0, 800.0));
    harness.run();
}

#[test]
fn click_interactions_across_overview_scanning_and_map() {
    let ctx = Context::default();
    let mut app = make_app(MotionPreset::Reduced);

    // Hover and click inside Overview with pointer events.
    let mut inp = raw_input_sized(1280.0, 800.0, 1.0);
    inp.events
        .push(Event::PointerMoved(Pos2::new(640.0, 120.0)));
    let _ = step(&mut app, &ctx, inp, 0.016);

    // Load map and simulate Sunburst click / hover / secondary click.
    let (tree, videos, _, _, _) = build_rich_tree(false);
    app.state.complete_scan_with_tree(1, tree);
    let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);

    let center = app.sunburst.layout_cache.cached_layout().unwrap().center;
    let mut hover_inp = raw_input_sized(1280.0, 800.0, 1.0);
    hover_inp
        .events
        .push(Event::PointerMoved(Pos2::new(center.x + 120.0, center.y)));
    let _ = step(&mut app, &ctx, hover_inp, 0.016);

    // Right click on a sector
    let mut rclick_inp = raw_input_sized(1280.0, 800.0, 1.0);
    rclick_inp.events.push(Event::PointerButton {
        pos: Pos2::new(center.x + 120.0, center.y),
        button: PointerButton::Secondary,
        pressed: true,
        modifiers: EguiMods::NONE,
    });
    let _ = step(&mut app, &ctx, rclick_inp, 0.016);

    // Click center hub (step up after drilling down)
    app.state.drill_down(videos, None);
    let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);
    let mut click_down = raw_input_sized(1280.0, 800.0, 1.0);
    click_down.events.push(Event::PointerButton {
        pos: Pos2::new(center.x, center.y),
        button: PointerButton::Primary,
        pressed: true,
        modifiers: EguiMods::NONE,
    });
    let _ = step(&mut app, &ctx, click_down, 0.016);
    let mut click_up = raw_input_sized(1280.0, 800.0, 1.0);
    click_up.events.push(Event::PointerButton {
        pos: Pos2::new(center.x, center.y),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: EguiMods::NONE,
    });
    let _ = step(&mut app, &ctx, click_up, 0.016);

    // Ghost petal & standalone module API smoke assertions
    app.state.clock.set_preset(MotionPreset::FullMotion);
    assert!(app.state.clock.motion.spawn_ghost_petal(
        Point2::new(100.0, 100.0),
        Point2::new(200.0, 50.0),
        Point2::new(300.0, 400.0),
        Rgba8::rgb(56, 189, 248),
    ));
    let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);

    // Touch action variants to ensure public enums stay clean
    let _ = (
        ChromeAction::ReturnToOverview,
        OverviewAction::ScanFolder,
        ScanningAction::Cancel(1),
        SidebarAction::ExpandSmallerObjects,
        CollectorAction::Clear,
        SunburstAction::StepUp,
    );
    let _ = (
        show_overview
            as fn(&mut egui::Ui, &troy_state::AppState, &ThemePalette) -> Vec<OverviewAction>,
        show_scanning
            as fn(&mut egui::Ui, &troy_state::AppState, &ThemePalette) -> Vec<ScanningAction>,
        show_sidebar
            as fn(&mut egui::Ui, &troy_state::AppState, &ThemePalette) -> Vec<SidebarAction>,
        show_toolbar
            as fn(&mut egui::Ui, &troy_state::AppState, &ThemePalette) -> Vec<ChromeAction>,
        show_toast_and_error
            as fn(&mut egui::Ui, &troy_state::AppState, &ThemePalette) -> Vec<ChromeAction>,
        show_quick_preview as fn(&Context, &troy_state::AppState, &ThemePalette) -> Vec<ChromeAction>,
        SizeUnit::Si,
        SunburstRenderer::default(),
    );
}

#[test]
fn interactive_clicks_with_kittest_harness() {
    use egui_kittest::kittest::Queryable;

    // 1. Overview buttons: + Scan Folder…, Scan, Unpin
    {
        let mut app = make_app(MotionPreset::Reduced);
        app.state.star_folder(PathBuf::from("C:\\Projects"));
        let mut harness = Harness::new_ui(move |ui| {
            let _ = app.render_ui(ui, 0.016);
        });
        harness.set_size(vec2(1280.0, 800.0));
        harness.run();
        harness.get_by_label("+ Scan Folder…").click();
        harness.run();
        harness.get_by_label("Unpin").click();
        harness.run();
    }

    // 2. Scanning Cancel button
    {
        let mut app = make_app(MotionPreset::Reduced);
        app.state.start_scan("C:\\", "System", false, 0.0, false);
        let mut harness = Harness::new_ui(move |ui| {
            let _ = app.render_ui(ui, 0.016);
        });
        harness.set_size(vec2(1280.0, 800.0));
        harness.run();
        harness.get_by_label("Cancel").click();
        harness.run();
    }

    // 3. Disk Map toolbar toggles + breadcrumbs + Collector expand/delete/cancel/clear
    {
        let mut app = make_app(MotionPreset::Reduced);
        let (mut tree, videos, big_file, _, _) = build_rich_tree(false);
        let _long = tree.add_child(
            NodeId::ROOT,
            "a_very_long_filename_that_must_be_truncated_cleanly_in_sidebar.tar.gz",
            NodeFlags::FILE,
            250_000_000,
            250_000_000,
        );
        tree.recompute_aggregates();
        app.state.complete_scan_with_tree(1, tree);
        let _ = app
            .state
            .stage_node_to_collector(big_file, app.services.policy.as_ref(), None);
        app.state.drill_down(videos, None);
        app.state.expand_smaller_objects();
        app.state.last_error = Some("Transient err".into());

        let mut harness = Harness::new_ui_state(
            |ui, app: &mut TroyUiApp| {
                app.render_ui(ui, 0.016);
            },
            app,
        );
        harness.set_size(vec2(1280.0, 800.0));
        harness.run();

        harness.get_by_label("System").click();
        harness.run();
        harness.get_by_label("Dark").click();
        harness.run();
        harness.get_by_label("SI").click();
        harness.run();
        harness.get_by_label("Reduced").click();
        harness.run();
        harness.get_by_label("Dismiss").click();
        harness.run();
        harness.get_by_label("Collapse").click();
        harness.run();
        harness.get_by_label("Expand").click();
        harness.run();
        harness.get_by_label("Delete").click();
        harness.run();
        assert!(harness.state().confirm_delete_dialog);
        assert!(!harness.state().state.collector.is_countdown_active());
        harness.get_by_label("Cancel").click();
        harness.run();
        assert!(!harness.state().confirm_delete_dialog);
        assert!(!harness.state().state.collector.is_countdown_active());
        harness.get_by_label("Delete").click();
        harness.run();
        harness.get_by_label("Confirm Delete").click();
        harness.run();
        assert!(!harness.state().confirm_delete_dialog);
        assert!(harness.state().state.collector.is_countdown_active());
        harness.get_by_label("Cancel  10.0s").click();
        harness.run();
        harness.get_by_label("Clear").click();
        harness.run();
        harness.get_by_label("Back").click();
        harness.run();
        harness.get_by_label("Rescan").click();
        harness.run();
        harness.get_by_label("‹ Overview").click();
        harness.run();
    }

    // 4. Quick Preview modal buttons
    {
        let mut app = make_app(MotionPreset::Reduced);
        let (tree, _, _, _, _) = build_rich_tree(false);
        app.state.complete_scan_with_tree(1, tree);
        app.state.preview = Some(PreviewContent {
            path: PathBuf::from("C:\\Data\\note.txt"),
            title: "note.txt".into(),
            size_bytes: 64,
            mime_hint: "text/plain".into(),
            kind: PreviewKind::TextSnippet("ok".into()),
        });
        let mut harness = Harness::new_ui(move |ui| {
            let _ = app.render_ui(ui, 0.016);
        });
        harness.set_size(vec2(1280.0, 800.0));
        harness.run();
        harness.get_by_label("Reveal in File Manager").click();
        harness.run();
        harness.get_by_label("Close (Esc)").click();
        harness.run();
    }
}

#[test]
fn deep_coverage_for_overview_menu_sunburst_drag_and_sidebar() {
    use egui_kittest::kittest::Queryable;

    // 1. Overview: click Scan on starred folder + open volume dropdown menu
    {
        let mut app = make_app(MotionPreset::Reduced);
        app.state.star_folder(PathBuf::from("C:\\Projects"));
        app.state.volumes.truncate(1); // single HDD volume so "Scan" & "v" labels are unique
        let mut harness = Harness::new_ui(move |ui| {
            let _ = app.render_ui(ui, 0.016);
        });
        harness.set_size(vec2(1280.0, 800.0));
        harness.run();

        harness.get_by_label("v").click();
        harness.run();
        harness.get_by_label("Reveal in File Manager").click();
        harness.run();

        harness.get_by_label("v").click();
        harness.run();
        harness.get_by_label("Quick Rescan").click();
        harness.run();
    }

    // 2. Overview: Scan as Administrator from menu
    {
        let mut app = make_app(MotionPreset::Reduced);
        app.state.volumes.truncate(1);
        let mut harness = Harness::new_ui(move |ui| {
            let _ = app.render_ui(ui, 0.016);
        });
        harness.set_size(vec2(1280.0, 800.0));
        harness.run();

        harness.get_by_label("v").click();
        harness.run();
        harness.get_by_label("Scan as Administrator").click();
        harness.run();
    }

    // 3. Overview: primary Scan button & hover gauge free↔used toggle
    {
        let mut app = make_app(MotionPreset::Reduced);
        app.state.volumes.truncate(1);
        let mut harness = Harness::new_ui(move |ui| {
            let _ = app.render_ui(ui, 0.016);
        });
        harness.set_size(vec2(1280.0, 800.0));
        harness.run();
        harness.get_by_label("Scan").click();
        harness.run();
    }

    // 4. Overview: hover over gauge and drop-zone hovered_files highlight
    {
        let ctx = Context::default();
        let mut app = make_app(MotionPreset::Reduced);
        let mut inp = raw_input_sized(1280.0, 800.0, 1.0);
        inp.events
            .push(Event::PointerMoved(Pos2::new(300.0, 108.0)));
        inp.hovered_files.push(egui::HoveredFile::default());
        let _ = step(&mut app, &ctx, inp, 0.016);
    }

    // 5. Sunburst: hover nested child (lineage spotlight), click sector, drag to bottom
    {
        let ctx = Context::default();
        let mut app = make_app(MotionPreset::FullMotion);
        let (tree, videos, big_file, _, _) = build_rich_tree(false);
        let clip_id = tree.children(videos).next().unwrap();
        app.state.complete_scan_with_tree(1, tree);

        // Warm up layout
        let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);
        let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);

        // Hover nested child to exercise collect_ancestors + is_descendant
        app.state.hover_node(Some(clip_id));
        let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);

        // Find exact centroid of Videos sector
        let layout = app.sunburst.layout_cache.cached_layout().unwrap().clone();
        let videos_sec = layout
            .sectors
            .iter()
            .find(|s| s.node_id == Some(videos))
            .unwrap();
        let pt = videos_sec.centroid(layout.center);

        // Simulate drag from Videos sector to bottom collector area
        let mut drag_start = raw_input_sized(1280.0, 800.0, 1.0);
        drag_start.events.push(Event::PointerButton {
            pos: Pos2::new(pt.x, pt.y),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: EguiMods::NONE,
        });
        let _ = step(&mut app, &ctx, drag_start, 0.016);

        let mut drag_move = raw_input_sized(1280.0, 800.0, 1.0);
        drag_move
            .events
            .push(Event::PointerMoved(Pos2::new(pt.x, 760.0)));
        let _ = step(&mut app, &ctx, drag_move, 0.016);

        let mut drag_end = raw_input_sized(1280.0, 800.0, 1.0);
        drag_end.events.push(Event::PointerButton {
            pos: Pos2::new(pt.x, 760.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: EguiMods::NONE,
        });
        let _ = step(&mut app, &ctx, drag_end, 0.016);

        // Also stage and click sidebar row + "+" button at right side
        let _ = app
            .state
            .stage_node_to_collector(big_file, app.services.policy.as_ref(), None);
        let mut side_move = raw_input_sized(1280.0, 800.0, 1.0);
        side_move
            .events
            .push(Event::PointerMoved(Pos2::new(1100.0, 86.0)));
        let _ = step(&mut app, &ctx, side_move, 0.016);

        let mut side_click = raw_input_sized(1280.0, 800.0, 1.0);
        side_click.events.push(Event::PointerButton {
            pos: Pos2::new(1100.0, 86.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: EguiMods::NONE,
        });
        let _ = step(&mut app, &ctx, side_click, 0.016);
        let mut side_up = raw_input_sized(1280.0, 800.0, 1.0);
        side_up.events.push(Event::PointerButton {
            pos: Pos2::new(1100.0, 86.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: EguiMods::NONE,
        });
        let _ = step(&mut app, &ctx, side_up, 0.016);

        // Click "+" quick-stage button on a sidebar row
        let mut plus_down = raw_input_sized(1280.0, 800.0, 1.0);
        plus_down.events.push(Event::PointerButton {
            pos: Pos2::new(1262.0, 86.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: EguiMods::NONE,
        });
        let _ = step(&mut app, &ctx, plus_down, 0.016);
        let mut plus_up = raw_input_sized(1280.0, 800.0, 1.0);
        plus_up.events.push(Event::PointerButton {
            pos: Pos2::new(1262.0, 86.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: EguiMods::NONE,
        });
        let _ = step(&mut app, &ctx, plus_up, 0.016);
    }

    // 6. Sunburst: click folder sector directly to drill down
    {
        let ctx = Context::default();
        let mut app = make_app(MotionPreset::Reduced);
        let (tree, videos, _, _, _) = build_rich_tree(false);
        app.state.complete_scan_with_tree(1, tree);
        let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);
        let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);

        let layout = app.sunburst.layout_cache.cached_layout().unwrap().clone();
        let videos_sec = layout
            .sectors
            .iter()
            .find(|s| s.node_id == Some(videos))
            .unwrap();
        let pt = videos_sec.centroid(layout.center);

        let mut down = raw_input_sized(1280.0, 800.0, 1.0);
        down.events.push(Event::PointerButton {
            pos: Pos2::new(pt.x, pt.y),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: EguiMods::NONE,
        });
        let _ = step(&mut app, &ctx, down, 0.016);
        let mut up = raw_input_sized(1280.0, 800.0, 1.0);
        up.events.push(Event::PointerButton {
            pos: Pos2::new(pt.x, pt.y),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: EguiMods::NONE,
        });
        let _ = step(&mut app, &ctx, up, 0.016);
        assert_eq!(app.state.current_root, videos);
    }

    // 7. Sidebar: secondary-click context menu on a folder row
    {
        let ctx = Context::default();
        let mut app = make_app(MotionPreset::Reduced);
        let (tree, _, _, _, _) = build_rich_tree(false);
        app.state.complete_scan_with_tree(1, tree);
        let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);
        let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);

        let mut rdown = raw_input_sized(1280.0, 800.0, 1.0);
        rdown.events.push(Event::PointerButton {
            pos: Pos2::new(1100.0, 86.0),
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: EguiMods::NONE,
        });
        let _ = step(&mut app, &ctx, rdown, 0.016);
        let mut rup = raw_input_sized(1280.0, 800.0, 1.0);
        rup.events.push(Event::PointerButton {
            pos: Pos2::new(1100.0, 86.0),
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: EguiMods::NONE,
        });
        let _ = step(&mut app, &ctx, rup, 0.016);
        // Next frame renders the open context menu
        let _ = step(&mut app, &ctx, raw_input_sized(1280.0, 800.0, 1.0), 0.016);
    }
}

#[test]
fn owner_filter_collector_table_and_backup_dialog_work_in_kittest() {
    let mut app = make_app(MotionPreset::Reduced);
    let (mut tree, videos, big_file, _, _) = build_rich_tree(false);
    // Assign two distinct owners to test multi-filtering.
    let clip = tree
        .children(videos)
        .find(|&id| tree.node(id).is_some_and(|n| n.flags.is_file()))
        .unwrap();
    tree.set_node_owner(clip, "DESKTOP\\Alice");
    tree.set_node_owner(big_file, "NT AUTHORITY\\SYSTEM");
    app.state.complete_scan_with_tree(1, tree);

    assert_eq!(app.state.owner_totals.len(), 2);
    assert!(app.state.selected_owners.is_empty());
    assert!(!app.state.is_owner_filter_active());

    // Selecting one owner shows ONLY that owner's exact files ("whatever we select is shown").
    let (first_owner, _, first_bytes) = app.state.owner_totals[0].clone();
    let (second_owner, _, second_bytes) = app.state.owner_totals[1].clone();
    app.state.toggle_owner(first_owner);
    assert!(app.state.is_owner_filter_active());
    assert_eq!(app.state.effective_node_bytes(NodeId::ROOT), first_bytes);

    // Selecting a second owner adds its bytes to the displayed total.
    app.state.toggle_owner(second_owner);
    assert!(app.state.is_owner_filter_active());
    assert_eq!(
        app.state.effective_node_bytes(NodeId::ROOT),
        first_bytes + second_bytes
    );

    // Unchecking the first leaves ONLY the second owner's exact bytes.
    app.state.toggle_owner(first_owner);
    assert_eq!(app.state.effective_node_bytes(NodeId::ROOT), second_bytes);

    // Unchecking the last selected owner (or clicking Show All) restores the full view (never 0 B!).
    app.state.toggle_owner(second_owner);
    assert!(!app.state.is_owner_filter_active());
    assert!(app.state.effective_node_bytes(NodeId::ROOT) >= first_bytes + second_bytes);

    // Selecting an owner while drilled down into an unrelated folder auto-surfaces to show its files.
    app.state.drill_down(videos, None);
    let sys_owner = app
        .state
        .owner_totals
        .iter()
        .find(|(_, name, _)| name == "NT AUTHORITY\\SYSTEM")
        .unwrap()
        .0;
    app.state.toggle_owner(sys_owner);
    assert_eq!(app.state.current_root, NodeId::ROOT);
    assert!(app.state.effective_node_bytes(NodeId::ROOT) > 0);

    // Show All / Clear restores unfiltered view cleanly.
    app.state.select_all_owners();
    assert!(!app.state.is_owner_filter_active());

    // Regression: single-owner / single-resource (4 GB) tree — clicking that owner must keep
    // showing 4 GB on the donut & sidebar (never 0 B), and leaf restricted dir stays selectable.
    {
        let mut single_app = make_app(MotionPreset::Reduced);
        let mut st = ScanTree::new("E:\\", SourceKind::Folder);
        let four_gb = 4_000_000_000u64;
        let single_file = st
            .add_child(NodeId::ROOT, "single_backup.iso", NodeFlags::FILE, four_gb, four_gb)
            .unwrap();
        st.recompute_aggregates();
        st.set_node_owner(single_file, "DESKTOP\\SingleOwner");
        single_app.state.complete_scan_with_tree(99, st);

        assert_eq!(single_app.state.owner_totals.len(), 1);
        assert_eq!(single_app.state.owner_totals[0].2, four_gb);
        let only_owner = single_app.state.owner_totals[0].0;
        single_app.state.toggle_owner(only_owner);
        assert!(single_app.state.is_owner_filter_active());
        assert_eq!(single_app.state.effective_node_bytes(NodeId::ROOT), four_gb);
        assert_eq!(single_app.state.effective_node_bytes(single_file), four_gb);
        assert!(!single_app.state.has_visible_children(single_file));
        // Unchecking the sole owner returns to full 4 GB (never 0 B!).
        single_app.state.toggle_owner(only_owner);
        assert!(!single_app.state.is_owner_filter_active());
        assert_eq!(single_app.state.effective_node_bytes(NodeId::ROOT), four_gb);
    }

    // Stage items and open expanded table + Backup dialog in kittest (verifies zero missing glyphs)
    app.state
        .stage_node_to_collector(videos, app.services.policy.as_ref(), None)
        .unwrap();
    app.state
        .stage_node_to_collector(big_file, app.services.policy.as_ref(), None)
        .unwrap();
    app.state.collector.set_expanded(true);
    app.state.collector.search_query = "iso".to_string();
    assert_eq!(app.state.collector.filtered_sorted_entries().len(), 1);
    app.state.collector.search_query.clear();
    app.state
        .collector
        .toggle_sort(troy_state::CollectorSortColumn::FullPath);
    assert_eq!(app.state.collector.filtered_sorted_entries().len(), 2);

    // Open Backup dialog and render both steps
    app.backup_dialog = Some(troy_ui::BackupDialogState::from_sources(
        app.state
            .collector
            .entries()
            .iter()
            .map(troy_platform::BackupSourceItem::from)
            .collect(),
    ));
    let mut harness = Harness::new_ui_state(
        |ui, app: &mut TroyUiApp| {
            app.render_ui(ui, 0.016);
        },
        app,
    );
    harness.set_size(vec2(1280., 800.));
    harness.run();
    // Switch to ZIP mode + confirming step
    if let Some(dlg) = harness.state_mut().backup_dialog.as_mut() {
        dlg.is_zip = true;
        dlg.confirming = true;
    }
    harness.run();
}

#[test]
fn network_folder_dialog_browse_validate_and_scan_in_kittest() {
    use egui_kittest::kittest::Queryable;

    let mut app = make_app(MotionPreset::Reduced);
    let requested = std::sync::Arc::new(std::sync::Mutex::new(Vec::<PathBuf>::new()));
    let req_c = std::sync::Arc::clone(&requested);
    app.on_scan_request = Some(Box::new(move |path, _, _, _| {
        req_c.lock().unwrap().push(path);
    }));
    app.pick_folder = Some(Box::new(|| Some(PathBuf::from(r"\\nas\media\videos"))));

    let mut harness = Harness::new_ui_state(
        |ui, app: &mut TroyUiApp| {
            let _ = app.render_ui(ui, 0.016);
        },
        app,
    );
    harness.set_size(vec2(1280., 800.));
    harness.run();

    // Open Network Path dialog from Storage overview.
    harness.get_by_label("Network Path…").click();
    harness.run();
    assert!(harness.state().network_folder_dialog.is_some());

    // Submit empty input -> validation error shown, dialog stays open.
    harness.get_by_label("Scan Folder").click();
    harness.run();
    assert!(harness
        .state()
        .network_folder_dialog
        .as_ref()
        .unwrap()
        .error
        .is_some());

    // Browse fills in the UNC path from the system picker, then Scan Folder dispatches it.
    harness.get_by_label("Browse…").click();
    harness.run();
    assert_eq!(
        harness
            .state()
            .network_folder_dialog
            .as_ref()
            .unwrap()
            .path_input,
        r"\\nas\media\videos"
    );
    harness.get_by_label("Scan Folder").click();
    harness.run();
    assert!(harness.state().network_folder_dialog.is_none());
    assert_eq!(
        requested.lock().unwrap().as_slice(),
        &[PathBuf::from(r"\\nas\media\videos")]
    );

    // Re-open and cancel via Cancel button.
    harness.get_by_label("Network Path…").click();
    harness.run();
    harness.get_by_label("Cancel").click();
    harness.run();
    assert!(harness.state().network_folder_dialog.is_none());

    // Verify automatic credential prompt when a network share requires username/password.
    harness.state_mut().connect_network_folder = Some(std::sync::Arc::new(|_, user, pass| {
        if user == Some("alice") && pass == Some("secret") {
            troy_platform::NetworkConnectResult::Ready
        } else {
            troy_platform::NetworkConnectResult::AuthRequired(
                "Authentication required".to_string(),
            )
        }
    }));
    harness.get_by_label("Network Path…").click();
    harness.run();
    harness.get_by_label("Scan Folder").click();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        harness.run();
        if harness
            .state()
            .network_folder_dialog
            .as_ref()
            .is_some_and(|d| d.use_credentials && !d.is_connecting())
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if let Some(dlg) = harness.state_mut().network_folder_dialog.as_mut() {
        dlg.username = "alice".to_string();
        dlg.password = "secret".to_string();
    }
    harness.run();
    harness.get_by_label("Connect & Scan").click();
    let deadline2 = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        harness.run();
        if harness.state().network_folder_dialog.is_none() {
            break;
        }
        assert!(std::time::Instant::now() < deadline2);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(requested.lock().unwrap().len(), 2);

    // Verify Backup dialog supports UNC network destinations with automatic username/password auth.
    let mut b_app = make_app(MotionPreset::Reduced);
    let authed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let authed_c = std::sync::Arc::clone(&authed);
    b_app.connect_network_folder = Some(std::sync::Arc::new(move |_, user, pass| {
        if user == Some("backup_user") && pass == Some("pw123") {
            authed_c.store(true, std::sync::atomic::Ordering::Release);
            troy_platform::NetworkConnectResult::Ready
        } else if authed_c.load(std::sync::atomic::Ordering::Acquire) {
            troy_platform::NetworkConnectResult::Ready
        } else {
            troy_platform::NetworkConnectResult::AuthRequired(
                "Authentication required for \\\\nas\\backups".to_string(),
            )
        }
    }));
    let mut bd = troy_ui::BackupDialogState::from_sources(vec![troy_platform::BackupSourceItem {
        path: PathBuf::from(r"C:\Data\archive.bin"),
        name: "archive.bin".to_string(),
        allocated_bytes: 1024,
        is_dir: false,
    }]);
    bd.destination_dir = r"\\nas\backups".to_string();
    b_app.backup_dialog = Some(bd);

    let mut bh = Harness::new_ui_state(
        |ui, app: &mut TroyUiApp| {
            let _ = app.render_ui(ui, 0.016);
        },
        b_app,
    );
    bh.set_size(vec2(1280., 800.));
    let dl = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        bh.run();
        if bh
            .state()
            .backup_dialog
            .as_ref()
            .is_some_and(|d| d.use_credentials && d.auth_error.is_some())
        {
            break;
        }
        assert!(std::time::Instant::now() < dl);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if let Some(d) = bh.state_mut().backup_dialog.as_mut() {
        d.username = "backup_user".to_string();
        d.password = "pw123".to_string();
    }
    bh.run();
    bh.get_by_label("Connect").click();
    let dl2 = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        bh.run();
        if bh
            .state()
            .backup_dialog
            .as_ref()
            .is_some_and(|d| !d.use_credentials && !d.is_authenticating())
        {
            break;
        }
        assert!(std::time::Instant::now() < dl2);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(authed.load(std::sync::atomic::Ordering::Acquire));
}

struct MockLocalization;

impl troy_ui::TroyStrings for MockLocalization {
    fn up_button(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("Вверх")
    }
    fn root_button(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("Корень")
    }
    fn stop_and_show_collected(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("Остановить и показать")
    }
    fn dest_tab_saved_connection(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("Сохранённое подключение")
    }
    fn continue_button(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("Продолжить ->")
    }
    fn confirm_and_start_button(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("Подтвердить и начать")
    }
}

struct MockDestinationPicker {
    stay_loading: Arc<std::sync::atomic::AtomicBool>,
}

impl troy_ui::DestinationPickerProvider for MockDestinationPicker {
    fn list_profiles(&self) -> Vec<troy_ui::SavedDestinationProfile> {
        vec![
            troy_ui::SavedDestinationProfile {
                id: "ssh-prod".to_string(),
                name: "prod-01.example.internal".to_string(),
                protocol: "SSH".to_string(),
                default_path: "/backups".to_string(),
                requires_password_prompt: true,
                blocked_by_policy: None,
            },
            troy_ui::SavedDestinationProfile {
                id: "ftp-blocked".to_string(),
                name: "legacy-ftp".to_string(),
                protocol: "FTP".to_string(),
                default_path: "/pub".to_string(),
                requires_password_prompt: false,
                blocked_by_policy: Some("Disabled by Enterprise Policy".to_string()),
            },
        ]
    }

    fn browse_subfolders(
        &self,
        profile_id: &str,
        path: &str,
        inline_secret: Option<&str>,
    ) -> troy_ui::RemoteBrowseOutcome {
        if profile_id == "ssh-prod" && inline_secret != Some("s3cr3t") {
            return troy_ui::RemoteBrowseOutcome::AuthRequired("Password required".to_string());
        }
        if self.stay_loading.load(std::sync::atomic::Ordering::SeqCst) {
            return troy_ui::RemoteBrowseOutcome::Loading;
        }
        if path == "/backups" {
            troy_ui::RemoteBrowseOutcome::Entries(vec![troy_ui::RemoteDirEntry {
                name: "daily".to_string(),
                full_path: "/backups/daily".to_string(),
                is_dir: true,
            }])
        } else {
            troy_ui::RemoteBrowseOutcome::Entries(Vec::new())
        }
    }

    fn probe_free_space(
        &self,
        _profile_id: &str,
        _path: &str,
        _inline_secret: Option<&str>,
    ) -> Result<Option<u64>, String> {
        Ok(Some(50_000_000_000))
    }
}

#[test]
fn embedded_mode_hides_overview_shows_source_badge_partial_stop_and_remote_destination_picker() {
    use egui_kittest::kittest::Queryable;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    let stay_loading = Arc::new(AtomicBool::new(true));
    let mut app = make_app(MotionPreset::Reduced);
    app.host_config = troy_ui::TroyUiHostConfig {
        embedded_mode: true,
        streamer_mode: false,
        source_info: Some(troy_ui::HostSourceInfo {
            protocol: "SSH".to_string(),
            display_label: "prod-01:/var/log".to_string(),
            masked_label: None,
            can_navigate_parent: true,
            can_navigate_root: true,
        }),
        strings: Arc::new(MockLocalization),
        theme_override: Some(ThemePalette::obsidian_dark()),
        destination_picker: Some(Box::new(MockDestinationPicker {
            stay_loading: Arc::clone(&stay_loading),
        })),
    };

    let nav_parent = Arc::new(AtomicBool::new(false));
    let nav_root = Arc::new(AtomicBool::new(false));
    let partial_id = Arc::new(AtomicU64::new(0));
    let remote_confirmed = Arc::new(std::sync::Mutex::new(None));

    let np = Arc::clone(&nav_parent);
    app.on_navigate_parent = Some(Box::new(move || np.store(true, Ordering::SeqCst)));
    let nr = Arc::clone(&nav_root);
    app.on_navigate_root = Some(Box::new(move || nr.store(true, Ordering::SeqCst)));
    let pid = Arc::clone(&partial_id);
    app.on_stop_and_show_partial = Some(Box::new(move |id| pid.store(id, Ordering::SeqCst)));
    let rc = Arc::clone(&remote_confirmed);
    app.on_remote_backup_confirm = Some(Box::new(move |req, dest| {
        *rc.lock().unwrap() = Some((req, dest));
    }));

    let mut harness = Harness::new_ui_state(
        |ui, app: &mut TroyUiApp| {
            let _ = app.render_ui(ui, 0.016);
        },
        app,
    );
    harness.set_size(vec2(1280., 800.));

    // 1. Idle embedded mode hides Overview and shows localized Up / Root / Rescan buttons.
    let rescan_calls = Arc::new(AtomicU64::new(0));
    let rc_rescan = Arc::clone(&rescan_calls);
    harness.state_mut().on_scan_request = Some(Box::new(move |_, _, _, _| {
        rc_rescan.fetch_add(1, Ordering::SeqCst);
    }));
    harness.run();
    assert!(harness.query_by_label("‹ Overview").is_none());
    harness.get_by_label("Rescan").click();
    harness.run();
    assert_eq!(
        rescan_calls.load(Ordering::SeqCst),
        1,
        "Rescan button in embedded idle/error state must trigger on_scan_request"
    );
    harness.get_by_label("Вверх").click();
    harness.run();
    assert!(nav_parent.load(Ordering::SeqCst));
    harness.get_by_label("Корень").click();
    harness.run();
    assert!(nav_root.load(Ordering::SeqCst));

    // 2. Scanning in embedded mode renders "Stop & Show Collected" and fires callback.
    let sid = harness
        .state_mut()
        .state
        .start_scan("/var/log", "prod-01:/var/log", false, 0.0, false);
    harness
        .state_mut()
        .state
        .on_scan_event(troy_model::ScanStreamEvent::Progress {
            request_id: sid,
            progress: ScanProgress {
                scanned_files: 250,
                scanned_dirs: 12,
                allocated_bytes: 1_048_576,
                logical_bytes: 1_048_576,
                files_per_sec: 500.0,
                current_path: "/var/log/nginx".to_string(),
                restricted_count: 0,
                protocol_mode: Some("SSH-exec".to_string()),
                node_cap_reached: false,
            },
        });
    harness.run();
    harness.get_by_label("Остановить и показать").click();
    harness.run();
    assert_eq!(partial_id.load(Ordering::SeqCst), sid);

    // 3. Partial + node-cap tree + Streamer Mode masking renders cleanly.
    let (mut tree, _, _, _, _) = build_rich_tree(false);
    tree.is_partial = true;
    tree.node_cap_reached = true;
    harness.state_mut().state.complete_scan_with_tree(sid, tree);
    harness.state_mut().host_config.streamer_mode = true;
    harness.run();

    // 4. Backup dialog with DestinationPickerProvider: Saved Connection + inline password + subfolder browse + confirm.
    harness.state_mut().host_config.streamer_mode = false;
    harness.state_mut().backup_dialog = Some(troy_ui::BackupDialogState::from_sources(vec![
        troy_platform::BackupSourceItem {
            path: PathBuf::from("/var/log/app.log"),
            name: "app.log".to_string(),
            allocated_bytes: 2048,
            is_dir: false,
        },
    ]));
    harness.run();
    harness.get_by_label("Сохранённое подключение").click();
    harness.run();
    if let Some(d) = harness.state_mut().backup_dialog.as_mut() {
        d.remote_inline_password = "s3cr3t".to_string();
    }
    // While provider returns RemoteBrowseOutcome::Loading, dialog stays non-blocking & polling.
    harness.step();
    assert!(harness.state().backup_dialog.as_ref().unwrap().is_authenticating());
    assert_eq!(
        harness.state().last_schedule,
        RepaintSchedule::AfterMs(66)
    );
    // Once background browse completes, next run receives Entries and stops polling.
    stay_loading.store(false, Ordering::SeqCst);
    harness.run();
    assert!(!harness.state().backup_dialog.as_ref().unwrap().is_authenticating());
    // Subfolder `daily` should now be browsable in the folder tree!
    harness.get_by_label("daily").click();
    harness.run();
    assert_eq!(
        harness.state().backup_dialog.as_ref().unwrap().remote_path,
        "/backups/daily"
    );
    harness.get_by_label("Продолжить ->").click();
    harness.run();
    harness.get_by_label("Подтвердить и начать").click();
    harness.run();

    let confirmed = remote_confirmed.lock().unwrap().take().expect("remote backup confirmed");
    assert_eq!(confirmed.1.profile_id, "ssh-prod");
    assert_eq!(confirmed.1.remote_path, "/backups/daily");
    assert_eq!(confirmed.1.inline_secret.as_deref(), Some("s3cr3t"));
    assert!(harness.state().backup_dialog.is_none());
}

struct NarrowToastLocalization;

impl troy_ui::TroyStrings for NarrowToastLocalization {
    fn overview_button(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("‹ Обзор")
    }
    fn toast_deletion_cancelled(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("Удаление отменено (локализация)")
    }
    fn toast_no_items_export(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("Нет элементов для экспорта (локализация)")
    }
    fn toast_exported_items(&self, count: usize, path: &str) -> String {
        format!("Экспортировано {count} в {path}")
    }
}

#[test]
fn narrow_high_dpi_modals_collector_scanning_and_localized_toasts() {
    use egui_kittest::kittest::Queryable;

    // 1. Narrow 175% DPI logical viewport (674x434 = 1180x760 @ 175%):
    //    Expanded Collector table + Backup modal + Delete confirm + Quick Preview stay clickable.
    let mut app = make_app(MotionPreset::Reduced);
    app.host_config.strings = Arc::new(NarrowToastLocalization);
    let (tree, videos, big_file, _, _) = build_rich_tree(false);
    app.state.complete_scan_with_tree(1, tree);
    app.state
        .stage_node_to_collector(videos, app.services.policy.as_ref(), None)
        .unwrap();
    app.state
        .stage_node_to_collector(big_file, app.services.policy.as_ref(), None)
        .unwrap();
    app.state.collector.set_expanded(true);
    app.state.collector.search_query = "no_such_match".to_string();

    let mut harness = Harness::new_ui_state(
        |ui, app: &mut TroyUiApp| {
            let _ = app.render_ui(ui, 0.016);
        },
        app,
    );
    harness.set_size(vec2(674.0, 434.0));
    harness.run();

    // Export XLSX with empty filtered rows exercises localized toast_no_items_export().
    harness.get_by_label("Export XLSX").click();
    harness.run();
    assert_eq!(
        harness.state().state.toast.as_ref().map(|t| t.text.as_str()),
        Some("Нет элементов для экспорта (локализация)")
    );

    // Clear search -> rows visible -> Backup modal fits 674x434 with Cancel clickable inside viewport.
    harness.state_mut().state.collector.search_query.clear();
    harness.run();
    harness.get_by_label("Backup").click();
    harness.run();
    assert!(harness.state().backup_dialog.is_some());
    harness.get_by_label("Cancel").click();
    harness.run();
    assert!(harness.state().backup_dialog.is_none());

    // Delete confirm -> Confirm Delete -> Cancel countdown exercises localized toast_deletion_cancelled().
    harness.get_by_label("Delete").click();
    harness.run();
    assert!(harness.state().confirm_delete_dialog);
    harness.get_by_label("Confirm Delete").click();
    harness.run();
    assert!(harness.state().state.collector.is_countdown_active());
    harness.get_by_label("Cancel  10.0s").click();
    harness.run();
    assert_eq!(
        harness.state().state.toast.as_ref().map(|t| t.text.as_str()),
        Some("Удаление отменено (локализация)")
    );

    // Localized standalone Overview icon button stays clickable by its localized accessible label.
    harness.get_by_label("‹ Обзор").click();
    harness.run();
    assert!(harness.state().state.tree.is_none());

    // 2. Narrow embedded Scanning screen (445x320 = 780x560 @ 175% DPI):
    //    Stop & Show and Cancel stay inside the card and clickable.
    let mut scan_app = make_app(MotionPreset::Reduced);
    scan_app.host_config.embedded_mode = true;
    scan_app.host_config.source_info = Some(troy_ui::HostSourceInfo {
        protocol: "SSH".to_string(),
        display_label: "prod-01:/var/log/very/long/path".to_string(),
        masked_label: None,
        can_navigate_parent: true,
        can_navigate_root: true,
    });
    let sid = scan_app
        .state
        .start_scan("/var/log", "prod-01:/var/log", true, 0.0, false);
    scan_app
        .state
        .on_scan_event(troy_model::ScanStreamEvent::Progress {
            request_id: sid,
            progress: ScanProgress {
                scanned_files: 1200,
                scanned_dirs: 42,
                allocated_bytes: 5_000_000,
                logical_bytes: 5_000_000,
                files_per_sec: 800.0,
                current_path: "/var/log/nginx/access.log".to_string(),
                restricted_count: 0,
                protocol_mode: Some("SSH-exec".to_string()),
                node_cap_reached: false,
            },
        });
    let stopped = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let stopped_c = Arc::clone(&stopped);
    scan_app.on_stop_and_show_partial = Some(Box::new(move |id| {
        stopped_c.store(id, std::sync::atomic::Ordering::SeqCst);
    }));
    let mut scan_harness = Harness::new_ui_state(
        |ui, app: &mut TroyUiApp| {
            let _ = app.render_ui(ui, 0.016);
        },
        scan_app,
    );
    scan_harness.set_size(vec2(445.0, 320.0));
    scan_harness.run();
    scan_harness.get_by_label("Stop & Show").click();
    scan_harness.run();
    assert_eq!(stopped.load(std::sync::atomic::Ordering::SeqCst), sid);
}

#[test]
fn posix_remote_tree_paths_never_contain_backslashes_in_collector_and_actions() {
    let mut app = make_app(MotionPreset::Reduced);
    let mut tree = ScanTree::new("/home/bandit0", SourceKind::CloudRemote);
    let readme = tree
        .add_child(NodeId::ROOT, "readme", NodeFlags::FILE, 2048, 2048)
        .unwrap();
    let sub = tree
        .add_child(NodeId::ROOT, "notes", NodeFlags::DIR, 0, 0)
        .unwrap();
    let inner = tree
        .add_child(sub, "todo.txt", NodeFlags::FILE, 512, 512)
        .unwrap();
    tree.recompute_aggregates();
    app.state.complete_scan_with_tree(1, tree);

    app.state
        .stage_node_to_collector(readme, app.services.policy.as_ref(), None)
        .unwrap();
    app.state
        .stage_node_to_collector(inner, app.services.policy.as_ref(), None)
        .unwrap();
    app.state.collector.set_expanded(true);

    let staged_paths: Vec<String> = app
        .state
        .collector
        .entries()
        .iter()
        .map(|e| e.path.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        staged_paths,
        vec![
            "/home/bandit0/readme".to_string(),
            "/home/bandit0/notes/todo.txt".to_string(),
        ]
    );
    assert!(staged_paths.iter().all(|p| !p.contains('\\')));

    let mut harness = Harness::new_ui_state(
        |ui, app: &mut TroyUiApp| {
            let _ = app.render_ui(ui, 0.016);
        },
        app,
    );
    harness.set_size(vec2(1280.0, 800.0));
    harness.run();
}

#[test]
fn sunburst_volume_capacity_badge_and_right_click_collector_toggle() {
    use egui_kittest::kittest::Queryable;

    let mut app = make_app(MotionPreset::Reduced);
    let mut tree = ScanTree::new(r"D:\StudioWork", SourceKind::Folder);
    tree.volume_total_bytes = 2_000_000_000_000;
    tree.volume_used_bytes = 1_380_000_000_000;
    let video = tree
        .add_child(NodeId::ROOT, "movie.mp4", NodeFlags::FILE, 800_000_000, 800_000_000)
        .unwrap();
    let other = tree
        .add_child(NodeId::ROOT, "archive.zip", NodeFlags::FILE, 200_000_000, 200_000_000)
        .unwrap();
    tree.recompute_aggregates();
    app.state.complete_scan_with_tree(1, tree);

    let mut harness = Harness::new_ui_state(
        |ui, app: &mut TroyUiApp| {
            let _ = app.render_ui(ui, 0.016);
        },
        app,
    );
    harness.set_size(vec2(1280.0, 800.0));
    harness.run();

    // Top-right volume space badge must show both Total (2.00 TB) and Free (620 GB).
    assert!(harness.query_by_label("Total").is_some());
    assert!(harness.query_by_label("2.00 TB").is_some());
    assert!(harness.query_by_label("Free").is_some());
    assert!(harness.query_by_label("620 GB").is_some());

    // Locate the painted sector center for `movie.mp4` and right-click it.
    let sector_pos = {
        let layout = harness
            .state()
            .sunburst
            .layout_cache
            .cached_layout()
            .expect("sunburst layout cached");
        let sec = layout
            .sectors
            .iter()
            .find(|s| s.node_id == Some(video))
            .expect("video sector");
        let a = sec.mid_angle();
        let r = sec.mid_radius();
        egui::pos2(layout.center.x + a.cos() * r, layout.center.y + a.sin() * r)
    };
    let _ = other;

    harness.input_mut().events.push(egui::Event::PointerMoved(sector_pos));
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: sector_pos,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: sector_pos,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    harness.step();

    // Context menu must expose "+  Add to Collector"; clicking it stages `movie.mp4`.
    harness.get_by_label("+  Add to Collector").click();
    harness.run();
    assert!(harness.state().state.collector.contains_node(video));

    // Right-clicking the same sector again must expose "✓  Remove from Collector"; clicking unstages it.
    harness.input_mut().events.push(egui::Event::PointerMoved(sector_pos));
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: sector_pos,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: sector_pos,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    harness.step();

    harness.get_by_label("×  Remove from Collector").click();
    harness.run();
    assert!(!harness.state().state.collector.contains_node(video));
}

#[test]
fn legend_omits_absent_categories_and_pins_present_category_until_toggled() {
    let ctx = Context::default();
    let mut app = make_app(MotionPreset::Reduced);
    // Tree with ONLY an archive file — ZERO Video, Image, Audio, etc.
    let mut tree = ScanTree::new(r"D:\ArchivesOnly", SourceKind::Folder);
    let zip = tree
        .add_child(NodeId::ROOT, "data.zip", NodeFlags::FILE, 500_000_000, 500_000_000)
        .unwrap();
    tree.recompute_aggregates();
    app.state.complete_scan_with_tree(1, tree);
    app.state.select_node(Some(zip));

    for _ in 0..3 {
        step(&mut app, &ctx, raw_input_sized(1280., 800., 1.), 0.016);
    }

    // Verify absent categories (Video, Image, Audio, Document, Code, App, Other) are NOT painted,
    // while Archive / ISO IS painted in the first category slot below "Files".
    let out_idle = ctx.run_ui(raw_input_sized(1280., 800., 1.), |ui| {
        let _ = app.render_ui(ui, 0.016);
    });
    let legend_texts: Vec<String> = out_idle
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.pos.x < 300.0 => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    assert!(
        legend_texts.iter().any(|t| t == "Archive / ISO"),
        "present Archive / ISO category must be shown; legend_texts={legend_texts:?}"
    );
    for absent in ["Video", "Image", "Audio", "Document", "Code / config", "App / library", "Other file"] {
        assert!(
            !legend_texts.iter().any(|t| t == absent),
            "absent category '{absent}' must NOT be shown in legend; legend_texts={legend_texts:?}"
        );
    }

    // Archive / ISO now sits in the first category slot below "Files" (x≈60, y≈200 on 1280x800).
    let first_cat_pos = Pos2::new(60., 200.);
    mouse(&mut app, &ctx, first_cat_pos, Some(true), EguiMods::NONE);
    mouse(&mut app, &ctx, first_cat_pos, Some(false), EguiMods::NONE);

    // Move pointer away to blank space — Archive stays pinned and center hub paints "Archive / ISO" + "500 MB".
    let out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1280., 800.))),
            events: vec![egui::Event::PointerMoved(Pos2::new(15., 700.))],
            ..Default::default()
        },
        |ui| {
            let _ = app.render_ui(ui, 0.016);
        },
    );
    let center_texts: Vec<String> = out
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.pos.x < 900.0 => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    assert!(
        center_texts.iter().any(|t| t == "500 MB"),
        "expected center hub to display 500 MB for pinned Archive; painted texts: {center_texts:?}"
    );
    assert!(
        center_texts.iter().any(|t| t == "100.0%"),
        "expected center hub to display 100.0% for pinned Archive; painted texts: {center_texts:?}"
    );

    // Clicking the same legend item again unpins it cleanly.
    mouse(&mut app, &ctx, first_cat_pos, Some(true), EguiMods::NONE);
    mouse(&mut app, &ctx, first_cat_pos, Some(false), EguiMods::NONE);
    let out_after = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1280., 800.))),
            events: vec![egui::Event::PointerMoved(Pos2::new(15., 700.))],
            ..Default::default()
        },
        |ui| {
            let _ = app.render_ui(ui, 0.016);
        },
    );
    let restored_500 = out_after.shapes.iter().any(|clipped| {
        matches!(&clipped.shape, egui::Shape::Text(t) if t.pos.x < 900.0 && t.galley.text() == "500 MB")
    });
    assert!(restored_500, "unpinning Archive must keep 500 MB in center hub");
}

fn build_all_categories_tree() -> ScanTree {
    let mut tree = ScanTree::new("C:\\AllTypes", SourceKind::LocalVolume);
    let samples = [
        ("clip.mp4", 400_000_000),
        ("photo.png", 180_000_000),
        ("track.flac", 120_000_000),
        ("backup.zip", 250_000_000),
        ("report.pdf", 90_000_000),
        ("main.rs", 70_000_000),
        ("setup.exe", 110_000_000),
        ("blob.bin", 60_000_000),
    ];
    let dir = tree
        .add_child(NodeId::ROOT, "Mixed", NodeFlags::DIR, 0, 0)
        .unwrap();
    for (name, size) in samples {
        tree.add_child(dir, name, NodeFlags::FILE, size, size)
            .unwrap();
    }
    tree.recompute_aggregates();
    tree
}

struct RussianLegendStrings;

impl troy_ui::TroyStrings for RussianLegendStrings {
    fn legend_folders(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("Папки")
    }
    fn legend_files(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("Файлы")
    }
    fn legend_by_branch(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("По ветке")
    }
    fn legend_by_extension(&self) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("По расширению")
    }
    fn file_category_label(&self, category: troy_model::FileCategory) -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed(match category {
            troy_model::FileCategory::Video => "Видео",
            troy_model::FileCategory::Image => "Изображение",
            troy_model::FileCategory::Audio => "Аудио",
            troy_model::FileCategory::Archive => "Архив / образ диска",
            troy_model::FileCategory::Document => "Документ",
            troy_model::FileCategory::Code => "Код / конфигурация",
            troy_model::FileCategory::Application => "Приложение / библиотека",
            troy_model::FileCategory::Other => "Другой файл",
        })
    }
}

fn green_embedded_host_palette() -> ThemePalette {
    ThemePalette {
        canvas: troy_model::Rgba8::rgb(8, 10, 9),
        surface: troy_model::Rgba8::rgb(18, 20, 19),
        specular_rim: troy_model::Rgba8::rgba(68, 108, 72, 90),
        divider: troy_model::Rgba8::rgba(224, 234, 222, 22),
        text_primary: troy_model::Rgba8::from_hex(0x00FF41),
        text_secondary: troy_model::Rgba8::rgb(132, 146, 134),
        accent_primary: troy_model::Rgba8::rgb(142, 214, 96),
        accent_secondary: troy_model::Rgba8::rgb(64, 116, 68),
        healthy: troy_model::Rgba8::rgb(142, 214, 96),
        warning: troy_model::Rgba8::rgb(226, 196, 110),
        critical: troy_model::Rgba8::rgb(232, 92, 96),
        is_dark: true,
        is_admin: false,
    }
}

fn text_shape_color(t: &egui::epaint::TextShape) -> egui::Color32 {
    if let Some(c) = t.override_text_color {
        return c;
    }
    t.galley
        .job
        .sections
        .first()
        .map_or(t.fallback_color, |s| s.format.color)
}

#[test]
fn embedded_default_1180x760_renders_vertical_legend_all_8_categories_and_original_troy_colors() {
    let ctx = Context::default();
    let mut app = make_app(MotionPreset::Reduced);
    app.host_config.embedded_mode = true;
    app.host_config.theme_override = Some(green_embedded_host_palette());
    let tree = build_all_categories_tree();
    app.state.complete_scan_with_tree(1, tree);
    app.state.owner_totals = vec![
        (1, "media-team".to_owned(), 861_000_000),
        (2, "Administrators".to_owned(), 224_000_000),
        (3, "alex.dev".to_owned(), 220_000_000),
        (4, "build-bot".to_owned(), 75_000_000),
    ];

    let size = vec2(1180.0, 760.0);
    for _ in 0..2 {
        step(&mut app, &ctx, raw_input_sized(size.x, size.y, 1.0), 0.016);
    }
    let mut out = ctx.run_ui(raw_input_sized(size.x, size.y, 1.0), |ui| {
        let _ = app.render_ui(ui, 0.016);
    });
    out.textures_delta.clear();

    let (layout_center, donut_left) = {
        let layout = app
            .sunburst
            .layout_cache
            .cached_layout()
            .expect("sunburst layout must be computed at 1180x760");
        (layout.center, layout.center.x - layout.outer_radius)
    };

    let orig_dark = ThemePalette::obsidian_dark();
    let orig_text = egui::Color32::from_rgba_unmultiplied(
        orig_dark.text_primary.r,
        orig_dark.text_primary.g,
        orig_dark.text_primary.b,
        orig_dark.text_primary.a,
    );
    let orig_muted = egui::Color32::from_rgba_unmultiplied(
        orig_dark.text_secondary.r,
        orig_dark.text_secondary.g,
        orig_dark.text_secondary.b,
        orig_dark.text_secondary.a,
    );

    let find_legend_text = |needle: &str| -> (egui::Pos2, f32, egui::Color32) {
        out.shapes
            .iter()
            .find_map(|clipped| {
                let egui::Shape::Text(t) = &clipped.shape else {
                    return None;
                };
                if t.pos.x < 300.0 && t.galley.text() == needle {
                    Some((t.pos, t.pos.x + t.galley.size().x, text_shape_color(t)))
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("expected legend text '{needle}' at 1180x760"))
    };

    let (folders_pos, folders_right, folders_col) = find_legend_text("Folders");
    let (files_pos, files_right, files_col) = find_legend_text("Files");
    let (_, _, branch_col) = find_legend_text("By branch");
    let (_, _, ext_col) = find_legend_text("By extension");

    // Must be stacked VERTICALLY like Original Troy, never collapsed horizontally.
    assert!(
        files_pos.y > folders_pos.y + 30.0,
        "Files ({}) must sit vertically below Folders ({})",
        files_pos.y,
        folders_pos.y
    );
    assert!(
        (files_pos.x - folders_pos.x).abs() < 1.0,
        "Files ({}) and Folders ({}) must share the same vertical column",
        files_pos.x,
        folders_pos.x
    );
    assert_eq!(folders_col, orig_text, "Folders must use Original Troy dark text color");
    assert_eq!(files_col, orig_text, "Files must use Original Troy dark text color");
    assert_eq!(branch_col, orig_muted, "By branch must use Original Troy muted color");
    assert_eq!(ext_col, orig_muted, "By extension must use Original Troy muted color");
    assert!(folders_right < donut_left, "Folders label must not overlap sunburst");
    assert!(files_right < donut_left, "Files label must not overlap sunburst");

    // Verify all 8 categories render vertically in Original Troy's exact order & colors.
    let expected_categories = [
        (troy_model::FileCategory::Video, "Video"),
        (troy_model::FileCategory::Image, "Image"),
        (troy_model::FileCategory::Audio, "Audio"),
        (troy_model::FileCategory::Archive, "Archive / ISO"),
        (troy_model::FileCategory::Document, "Document"),
        (troy_model::FileCategory::Code, "Code / config"),
        (troy_model::FileCategory::Application, "App / library"),
        (troy_model::FileCategory::Other, "Other file"),
    ];
    let mut prev_y = files_pos.y;
    for (cat, label) in expected_categories {
        let (pos, right, col) = find_legend_text(label);
        assert!(
            pos.y > prev_y + 10.0,
            "category '{label}' y={} must sit strictly below previous y={}",
            pos.y,
            prev_y
        );
        assert_eq!(col, orig_text, "category '{label}' must use Original Troy text color");
        assert!(
            right <= donut_left,
            "category '{label}' right={right} must stay clear of donut_left={donut_left}"
        );
        let expected_dot = orig_dark.map_file_color(cat, 0, 0).to_srgba8();
        let expected_dot_c32 = egui::Color32::from_rgba_unmultiplied(
            expected_dot.r,
            expected_dot.g,
            expected_dot.b,
            expected_dot.a,
        );
        let dot_found = out.shapes.iter().any(|clipped| {
            matches!(
                &clipped.shape,
                egui::Shape::Circle(c)
                    if c.center.x < 60.0
                        && (c.center.y - (pos.y + 6.0)).abs() < 12.0
                        && c.fill == expected_dot_c32
            )
        });
        assert!(
            dot_found,
            "expected Original Troy colored dot {expected_dot_c32:?} for category '{label}' near y={}",
            pos.y
        );
        prev_y = pos.y;
    }

    // Files solid swatch must use Original Troy sky-blue tint rgb(116, 201, 255).
    let expected_swatch = egui::Color32::from_rgb(116, 201, 255);
    let has_files_swatch = out.shapes.iter().any(|clipped| {
        matches!(
            &clipped.shape,
            egui::Shape::Rect(r) if r.rect.left() < 40.0 && r.fill == expected_swatch
        )
    });
    assert!(
        has_files_swatch,
        "Files swatch must use Original Troy sky-blue tint {expected_swatch:?}"
    );

    // Pinning Folders under a green host theme must still paint Original Troy sky-blue #38BDF8 in the hub.
    let folders_click = egui::pos2(folders_pos.x + 10.0, folders_pos.y + 6.0);
    for pressed in [true, false] {
        let mut inp = raw_input_sized(size.x, size.y, 1.0);
        inp.events.push(egui::Event::PointerMoved(folders_click));
        inp.events.push(egui::Event::PointerButton {
            pos: folders_click,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: EguiMods::NONE,
        });
        step(&mut app, &ctx, inp, 0.016);
    }
    let mut inp = raw_input_sized(size.x, size.y, 1.0);
    inp.events
        .push(egui::Event::PointerMoved(Pos2::new(15.0, 700.0)));
    let mut out_pinned = ctx.run_ui(inp, |ui| {
        let _ = app.render_ui(ui, 0.016);
    });
    out_pinned.textures_delta.clear();
    let orig_accent = egui::Color32::from_rgba_unmultiplied(
        orig_dark.accent_primary.r,
        orig_dark.accent_primary.g,
        orig_dark.accent_primary.b,
        orig_dark.accent_primary.a,
    );
    let hub_uses_troy_blue = out_pinned.shapes.iter().any(|clipped| {
        matches!(
            &clipped.shape,
            egui::Shape::Text(t)
                if (t.pos.x - layout_center.x).abs() < 80.0
                    && (t.pos.y - layout_center.y).abs() < 60.0
                    && text_shape_color(t) == orig_accent
        )
    });
    assert!(
        hub_uses_troy_blue,
        "pinned Folders hub readout must use Original Troy accent {orig_accent:?}, not green host accent"
    );
}

#[test]
fn vertical_legend_fits_all_8_russian_categories_with_owners_across_desktop_and_dpi_viewports() {
    let expected_ru = [
        "Видео",
        "Изображение",
        "Аудио",
        "Архив / образ диска",
        "Документ",
        "Код / конфигурация",
        "Приложение / библиотека",
        "Другой файл",
    ];

    for (w, h) in [(1240.0_f32, 800.0_f32), (1180.0, 760.0), (1020.0, 640.0)] {
        let ctx = Context::default();
        let mut app = make_app(MotionPreset::Reduced);
        app.host_config.embedded_mode = true;
        app.host_config.theme_override = Some(green_embedded_host_palette());
        app.host_config.strings = std::sync::Arc::new(RussianLegendStrings);
        let tree = build_all_categories_tree();
        app.state.complete_scan_with_tree(1, tree);
        app.state.owner_totals = vec![
            (1, "postgres".to_owned(), 1_010_000_000),
            (2, "media-svc".to_owned(), 721_000_000),
            (3, "backup".to_owned(), 629_000_000),
        ];

        for _ in 0..2 {
            step(&mut app, &ctx, raw_input_sized(w, h, 1.0), 0.016);
        }
        let mut out = ctx.run_ui(raw_input_sized(w, h, 1.0), |ui| {
            let _ = app.render_ui(ui, 0.016);
        });
        out.textures_delta.clear();

        let layout = app
            .sunburst
            .layout_cache
            .cached_layout()
            .expect("sunburst layout must exist");
        let donut_left = layout.center.x - layout.outer_radius;

        let mut prev_y = 0.0_f32;
        for label in expected_ru {
            let found = out.shapes.iter().find_map(|clipped| {
                let egui::Shape::Text(t) = &clipped.shape else {
                    return None;
                };
                if t.pos.x < 300.0 && t.galley.text() == label {
                    Some((t.pos, t.pos.x + t.galley.size().x))
                } else {
                    None
                }
            });
            let (pos, right) = found.unwrap_or_else(|| {
                panic!("missing Russian legend category '{label}' at {w}x{h} with Owners panel")
            });
            assert!(
                pos.y > prev_y,
                "category '{label}' must stack vertically at {w}x{h}"
            );
            assert!(
                right <= donut_left + 1.0,
                "Russian legend '{label}' right={right} overlapped donut_left={donut_left} at {w}x{h}"
            );
            prev_y = pos.y;
        }
    }
}

#[test]
fn backup_dialog_remote_connection_combobox_switches_profiles_and_probes_once() {
    use egui_kittest::kittest::Queryable;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MultiProfilePicker {
        probe_calls: Arc<AtomicUsize>,
    }

    impl troy_ui::DestinationPickerProvider for MultiProfilePicker {
        fn list_profiles(&self) -> Vec<troy_ui::SavedDestinationProfile> {
            vec![
                troy_ui::SavedDestinationProfile {
                    id: "ssh-alpha".to_string(),
                    name: "alpha.internal".to_string(),
                    protocol: "SSH".to_string(),
                    default_path: "/srv/alpha".to_string(),
                    requires_password_prompt: false,
                    blocked_by_policy: None,
                },
                troy_ui::SavedDestinationProfile {
                    id: "sftp-beta".to_string(),
                    name: "beta.internal".to_string(),
                    protocol: "SFTP".to_string(),
                    default_path: "/mnt/beta".to_string(),
                    requires_password_prompt: false,
                    blocked_by_policy: None,
                },
                troy_ui::SavedDestinationProfile {
                    id: "ftp-denied".to_string(),
                    name: "blocked.internal".to_string(),
                    protocol: "FTP".to_string(),
                    default_path: "/pub".to_string(),
                    requires_password_prompt: false,
                    blocked_by_policy: Some("Disabled by policy".to_string()),
                },
            ]
        }

        fn browse_subfolders(
            &self,
            profile_id: &str,
            path: &str,
            _inline_secret: Option<&str>,
        ) -> troy_ui::RemoteBrowseOutcome {
            troy_ui::RemoteBrowseOutcome::Entries(vec![troy_ui::RemoteDirEntry {
                name: format!("sub-{profile_id}"),
                full_path: format!("{}/sub-{profile_id}", path.trim_end_matches('/')),
                is_dir: true,
            }])
        }

        fn probe_free_space(
            &self,
            _profile_id: &str,
            _path: &str,
            _inline_secret: Option<&str>,
        ) -> Result<Option<u64>, String> {
            self.probe_calls.fetch_add(1, Ordering::SeqCst);
            Ok(Some(50_000_000_000))
        }
    }

    let probe_calls = Arc::new(AtomicUsize::new(0));
    let mut app = make_app(MotionPreset::Reduced);
    app.host_config = troy_ui::TroyUiHostConfig {
        embedded_mode: true,
        streamer_mode: false,
        source_info: Some(troy_ui::HostSourceInfo {
            protocol: "SSH".to_string(),
            display_label: "alpha.internal:/".to_string(),
            masked_label: None,
            can_navigate_parent: false,
            can_navigate_root: false,
        }),
        strings: Arc::new(troy_ui::DefaultEnglishStrings),
        theme_override: Some(ThemePalette::obsidian_dark()),
        destination_picker: Some(Box::new(MultiProfilePicker {
            probe_calls: Arc::clone(&probe_calls),
        })),
    };
    app.backup_dialog = Some(troy_ui::BackupDialogState::from_sources(vec![
        troy_platform::BackupSourceItem {
            path: PathBuf::from("/var/log"),
            name: "log".to_string(),
            allocated_bytes: 4096,
            is_dir: true,
        },
    ]));
    // Verify descriptive Item #3 default backup names on initialization.
    {
        let dlg = app.backup_dialog.as_ref().unwrap();
        assert!(
            dlg.folder_name.starts_with("log_TroyBackup_"),
            "unexpected folder_name: {}",
            dlg.folder_name
        );
        assert!(
            dlg.archive_name.starts_with("log_TroyBackup_") && dlg.archive_name.ends_with(".zip"),
            "unexpected archive_name: {}",
            dlg.archive_name
        );
    }

    let mut harness = egui_kittest::Harness::builder()
        .with_size(vec2(1024.0, 720.0))
        .build_ui_state(
            |ui, app: &mut TroyUiApp| {
                let _ = app.render_ui(ui, 0.016);
            },
            app,
        );
    harness.run();

    // Switch to Saved Connection tab — auto-selects first unblocked profile (`ssh-alpha`) and probes once.
    harness.get_by_label("Saved Connection").click();
    harness.run();
    assert_eq!(
        harness
            .state()
            .backup_dialog
            .as_ref()
            .unwrap()
            .selected_profile_id
            .as_deref(),
        Some("ssh-alpha")
    );
    let calls_after_initial = probe_calls.load(Ordering::SeqCst);
    assert_eq!(calls_after_initial, 1, "probe_free_space must run once on initial load");

    // Stepping additional frames must NOT re-trigger probe_free_space!
    for _ in 0..5 {
        harness.step();
    }
    assert_eq!(
        probe_calls.load(Ordering::SeqCst),
        1,
        "probe_free_space must never fire per-frame while idle"
    );

    // Open the ComboBox dropdown (labelled by "Destination connection:") and switch to `[SFTP] beta.internal`.
    harness
        .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Destination connection:")
        .click();
    harness.run();
    harness.get_by_label("[SFTP] beta.internal").click();
    harness.run();

    let dlg = harness.state().backup_dialog.as_ref().unwrap();
    assert_eq!(dlg.selected_profile_id.as_deref(), Some("sftp-beta"));
    assert_eq!(dlg.remote_path, "/mnt/beta");
    assert!(
        dlg.remote_entries.iter().any(|e| e.name == "sub-sftp-beta"),
        "switching profile in dropdown must browse the new connection's default path"
    );
    assert_eq!(
        probe_calls.load(Ordering::SeqCst),
        2,
        "probe_free_space should fire exactly once more for the newly selected profile"
    );
}

#[test]
fn remote_ssh_root_backup_to_local_dir_allows_continue_without_false_recursion() {
    use egui_kittest::kittest::Queryable;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let local_dest = std::env::temp_dir().join(format!(
        "troy-ui-remote-backup-test-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&local_dest).unwrap();
    let _guard = TempDirGuard(local_dest.clone());

    let mut app = make_app(MotionPreset::Reduced);
    app.host_config = troy_ui::TroyUiHostConfig {
        embedded_mode: true,
        streamer_mode: false,
        source_info: Some(troy_ui::HostSourceInfo {
            protocol: "SSH".to_string(),
            display_label: "bandit@remote:/".to_string(),
            masked_label: None,
            can_navigate_parent: false,
            can_navigate_root: false,
        }),
        strings: Arc::new(troy_ui::DefaultEnglishStrings),
        theme_override: Some(ThemePalette::obsidian_dark()),
        destination_picker: None,
    };
    app.connect_network_folder = Some(Arc::new(|_path, _user, _pass| {
        troy_platform::NetworkConnectResult::Ready
    }));
    // Source is remote `/` AND a path matching `local_dest` (simulating Linux `/home/user` on remote -> local `/home/user`).
    let mut dlg = troy_ui::BackupDialogState::from_sources(vec![
        troy_platform::BackupSourceItem {
            path: PathBuf::from("/"),
            name: "/".to_string(),
            allocated_bytes: 1024,
            is_dir: true,
        },
        troy_platform::BackupSourceItem {
            path: local_dest.clone(),
            name: "same_local_path_on_remote_host".to_string(),
            allocated_bytes: 1024,
            is_dir: true,
        },
    ]);
    dlg.destination_dir = local_dest.to_string_lossy().into_owned();
    app.backup_dialog = Some(dlg);

    let mut harness = egui_kittest::Harness::builder()
        .with_size(vec2(1024.0, 720.0))
        .build_ui_state(
            |ui, app: &mut TroyUiApp| {
                let _ = app.render_ui(ui, 0.016);
            },
            app,
        );
    // Let background disk probe complete and repaint.
    for _ in 0..20 {
        harness.step();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    harness.run();

    // Must NOT reject as infinite recursion — Continue must advance to confirming step!
    harness.get_by_label("Continue ->").click();
    harness.run();
    assert!(
        harness.state().backup_dialog.as_ref().unwrap().confirming,
        "remote SSH source -> local destination must advance past validation without false infinite-recursion error"
    );
}
