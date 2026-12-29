//! Six-language (`ru`, `en`, `de`, `es`, `fr`, `zh`) localization provider for
//! embedded Troy Disk Auditor inside QUASAR Terminal.

#![allow(dead_code)]

use std::borrow::Cow;

use troy_model::{FileCategory, MotionPreset, SizeUnit, ThemeMode};
use troy_platform::ZipCompressionLevel;
use troy_ui::TroyStrings;

/// QUASAR-backed implementation of [`TroyStrings`] delegating every user-facing
/// label, tooltip, dialog, and status string to `crate::i18n`.
#[derive(Debug, Default, Clone, Copy)]
pub struct QuasarTroyStrings;

#[inline]
fn tr(key: &'static str) -> Cow<'static, str> {
    Cow::Borrowed(crate::i18n::text(key))
}

impl TroyStrings for QuasarTroyStrings {
    // ── Toolbar & Chrome ───────────────────────────────────────────────────
    fn app_brand(&self) -> Cow<'static, str> {
        Cow::Borrowed("QZARTEC")
    }

    fn app_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Troy Disk Auditor")
    }

    fn overview_button(&self) -> Cow<'static, str> {
        tr("msg.6aa73e0b0296ee43")
    }

    fn overview_tooltip(&self) -> Cow<'static, str> {
        tr("msg.bd3a5be11e2addf7")
    }

    fn back_button(&self) -> Cow<'static, str> {
        tr("msg.1a9fb1f3cf8e189a")
    }

    fn go_up_tooltip(&self) -> Cow<'static, str> {
        tr("msg.fc62317d33d89386")
    }

    fn up_button(&self) -> Cow<'static, str> {
        tr("msg.357ccc3e75b952de")
    }

    fn up_parent_tooltip(&self) -> Cow<'static, str> {
        tr("msg.739e488a5554591a")
    }

    fn root_button(&self) -> Cow<'static, str> {
        tr("msg.72b3a8e7f9ee4692")
    }

    fn root_tooltip(&self) -> Cow<'static, str> {
        tr("msg.c7d71c77f50fb6c0")
    }

    fn rescan_button(&self) -> Cow<'static, str> {
        tr("msg.5fe754f763ca5626")
    }

    fn admin_badge(&self) -> Cow<'static, str> {
        tr("msg.6c7719973e580a03")
    }

    fn partial_badge(&self) -> Cow<'static, str> {
        tr("msg.b7211aba59a69c3e")
    }

    fn partial_badge_tooltip(&self) -> Cow<'static, str> {
        tr("msg.9bc1abca3df5ba1e")
    }

    fn node_cap_badge(&self) -> Cow<'static, str> {
        tr("msg.ba3d4e76f0520f4c")
    }

    fn node_cap_badge_tooltip(&self) -> Cow<'static, str> {
        tr("msg.747d2fb8aad8cb02")
    }

    fn theme_label(&self, mode: ThemeMode) -> Cow<'static, str> {
        match mode {
            ThemeMode::System => tr("msg.3860f5977042bcec"),
            ThemeMode::Dark => tr("msg.1eecfcaa7bdb1269"),
            ThemeMode::Light => tr("msg.f0cd3a6033724d44"),
        }
    }

    fn theme_tooltip(&self) -> Cow<'static, str> {
        tr("msg.b47a7b22742dc6cb")
    }

    fn size_unit_label(&self, unit: SizeUnit) -> Cow<'static, str> {
        match unit {
            SizeUnit::Si => tr("msg.8b4cd2dd8894acd8"),
            SizeUnit::Iec => tr("msg.ead82655c0b3b20b"),
        }
    }

    fn size_unit_tooltip(&self) -> Cow<'static, str> {
        tr("msg.1efbf122c820ef1d")
    }

    fn motion_label(&self, preset: MotionPreset) -> Cow<'static, str> {
        match preset {
            MotionPreset::FullMotion => tr("msg.0658ec1d026719ee"),
            MotionPreset::Eco => tr("msg.59f06dce0ac645a8"),
            MotionPreset::Reduced => tr("msg.bfa60aff6f1464ec"),
        }
    }

    fn motion_tooltip(&self) -> Cow<'static, str> {
        tr("msg.78693467234565ed")
    }

    fn error_banner(&self, err: &str) -> String {
        crate::tr_format!("msg.6ac73f979706db07", error = err)
    }

    fn dismiss_button(&self) -> Cow<'static, str> {
        tr("msg.0a2a4b8377619b34")
    }

    fn embedded_idle_hint(&self) -> Cow<'static, str> {
        tr("msg.02030ff9ed90b368")
    }

    fn streamer_hidden_label(&self) -> Cow<'static, str> {
        tr("msg.5b886e5539fe9187")
    }

    // ── Quick Preview ──────────────────────────────────────────────────────
    fn quick_preview_title(&self, title: &str) -> String {
        crate::tr_format!("msg.4dcdbe465948caf8", title = title)
    }

    fn quick_preview_image_info(&self, format: &str, width: u32, height: u32) -> String {
        crate::tr_format!(
            "msg.d588a5671b9b919a",
            format = format,
            width = width,
            height = height
        )
    }

    fn quick_preview_metadata_only(&self) -> Cow<'static, str> {
        tr("msg.bbfd7d0b8fb75b19")
    }

    fn reveal_in_file_manager(&self) -> Cow<'static, str> {
        tr("msg.574eb397e3d82080")
    }

    fn close_esc(&self) -> Cow<'static, str> {
        tr("msg.202ae07f386b3ade")
    }

    // ── Scanning Screen ────────────────────────────────────────────────────
    fn scanning_status_queued_hdd(&self) -> Cow<'static, str> {
        tr("msg.b97db03a71a72eaa")
    }

    fn scanning_status_admin(&self) -> Cow<'static, str> {
        tr("msg.c8020e373bdd6160")
    }

    fn scanning_status_active(&self) -> Cow<'static, str> {
        tr("msg.67d8a8ca2370a8e6")
    }

    fn cancel_button(&self) -> Cow<'static, str> {
        tr("msg.8fbe9b75cbdfbfa6")
    }

    fn stop_and_show_collected(&self) -> Cow<'static, str> {
        tr("msg.5e189b87f89f0aa6")
    }

    fn stop_and_show_collected_tooltip(&self) -> Cow<'static, str> {
        tr("msg.57414745fc900ef5")
    }

    fn stat_space_analyzed(&self) -> Cow<'static, str> {
        tr("msg.881dacec9ba33bcc")
    }

    fn stat_files_scanned(&self) -> Cow<'static, str> {
        tr("msg.e852be62aa76b56a")
    }

    fn stat_scan_speed(&self) -> Cow<'static, str> {
        tr("msg.4c0c38f26ab06ce2")
    }

    // ── Sidebar & Map Key ──────────────────────────────────────────────────
    fn folder_fallback(&self) -> Cow<'static, str> {
        tr("msg.73a0f69d548df647")
    }

    fn collapse_smaller(&self) -> Cow<'static, str> {
        tr("msg.841d64c0a2979851")
    }

    fn empty_folder(&self) -> Cow<'static, str> {
        tr("msg.14e6a6f9816f8333")
    }

    fn smaller_items_count(&self, count: usize) -> String {
        crate::tr_format!("msg.59fb1c1ab10c6c0c", count = count)
    }

    fn marker_folder(&self) -> Cow<'static, str> {
        tr("msg.73a0f69d548df647")
    }

    fn marker_hard_link(&self) -> Cow<'static, str> {
        tr("msg.9d901147ff5573f1")
    }

    fn marker_additional_hard_link(&self) -> Cow<'static, str> {
        tr("msg.57cd443f596fde02")
    }

    fn marker_symlink(&self) -> Cow<'static, str> {
        tr("msg.cee03da240c61985")
    }

    fn marker_restricted(&self) -> Cow<'static, str> {
        tr("msg.1b104d6e9fd0b8a2")
    }

    fn marker_hidden_space(&self) -> Cow<'static, str> {
        tr("msg.8156e9eac7608d8b")
    }

    fn marker_smaller_items(&self) -> Cow<'static, str> {
        tr("msg.7cb5eca0e165951d")
    }

    fn file_category_label(&self, category: FileCategory) -> Cow<'static, str> {
        match category {
            FileCategory::Image => tr("msg.e5f534734c3678af"),
            FileCategory::Video => tr("msg.f92fafb4c00a9f5c"),
            FileCategory::Audio => tr("msg.1718e90d59c50436"),
            FileCategory::Document => tr("msg.0d14ef5f3ecc8899"),
            FileCategory::Archive => tr("msg.61df7fdfed4a182d"),
            FileCategory::Code => tr("msg.353ad2e8717bbeb4"),
            FileCategory::Application => tr("msg.65796517c4c00909"),
            FileCategory::Other => tr("msg.a41e77b7380f8390"),
        }
    }

    fn legend_file_types(&self) -> Cow<'static, str> {
        tr("msg.e14aed71c3e022d5")
    }

    fn legend_category_label(&self, category: FileCategory) -> Cow<'static, str> {
        match category {
            FileCategory::Video => tr("msg.f92fafb4c00a9f5c"),
            FileCategory::Image => tr("msg.0a6258a5f30f27c8"),
            FileCategory::Audio => tr("msg.1718e90d59c50436"),
            FileCategory::Archive => tr("msg.37141b7680c896ff"),
            FileCategory::Document => tr("msg.dc9694fc6c531900"),
            FileCategory::Code => tr("msg.606c83fc6554f062"),
            FileCategory::Application => tr("msg.fa7ee38ccefbb0fc"),
            FileCategory::Other => tr("msg.237c9642a3c8e5e7"),
        }
    }

    fn sb_legend_group_count(&self, is_folder: bool, count: u64) -> String {
        troy_ui::LocalizedStrings::from_code(crate::i18n::language().code())
            .sb_legend_group_count(is_folder, count)
    }

    fn legend_folders(&self) -> Cow<'static, str> {
        tr("msg.3005c1bc505f2ead")
    }

    fn legend_files(&self) -> Cow<'static, str> {
        tr("msg.9088ca9c0de94ffd")
    }

    fn legend_by_branch(&self) -> Cow<'static, str> {
        tr("msg.497fa5d07d78aac3")
    }

    fn legend_by_extension(&self) -> Cow<'static, str> {
        tr("msg.e69bdfdd60571cb9")
    }

    fn tooltip_busy_in_task(&self) -> Cow<'static, str> {
        tr("msg.f858cf6337345707")
    }

    fn tooltip_included_with_parent(&self) -> Cow<'static, str> {
        tr("msg.61cb012c905e18dd")
    }

    fn tooltip_remove_from_collector(&self) -> Cow<'static, str> {
        tr("msg.807b9034faa665a1")
    }

    fn tooltip_protected_path(&self) -> Cow<'static, str> {
        tr("msg.8bf5052fa649f473")
    }

    fn tooltip_cannot_add_collector(&self) -> Cow<'static, str> {
        tr("msg.63a68ae0a3910591")
    }

    fn tooltip_mark_for_deletion(&self) -> Cow<'static, str> {
        tr("msg.c8993d1dedc919f4")
    }

    fn open_folder(&self) -> Cow<'static, str> {
        tr("msg.cfbf342a295b095a")
    }

    fn select_action(&self) -> Cow<'static, str> {
        tr("msg.38aa0ac1ffe1a361")
    }

    fn quick_preview_action(&self) -> Cow<'static, str> {
        tr("msg.2529fe8727f0deb0")
    }

    fn rescan_folder_action(&self) -> Cow<'static, str> {
        tr("msg.a8eb4de9fcd4eacf")
    }

    fn reset_zoom_action(&self) -> Cow<'static, str> {
        tr("msg.b40f0749a6635a64")
    }

    // ── Collector & Delete Confirmation ────────────────────────────────────
    fn collector_title(&self) -> Cow<'static, str> {
        tr("msg.87fcd6a540f5213a")
    }

    fn collector_empty_hint(&self) -> Cow<'static, str> {
        tr("msg.34a5cffdafc5e1dc")
    }

    fn item_count_summary(&self, count: usize, formatted_size: &str) -> String {
        crate::tr_format!("msg.81d0fc00cd769ef5", count = count, size = formatted_size)
    }

    fn delete_button(&self) -> Cow<'static, str> {
        tr("msg.be99b13612015a48")
    }

    fn backup_button(&self) -> Cow<'static, str> {
        tr("msg.9eb508eda2fcd8cd")
    }

    fn backup_tooltip(&self) -> Cow<'static, str> {
        tr("msg.de05ba7b7c9bd17b")
    }

    fn expand_button(&self) -> Cow<'static, str> {
        tr("msg.5a24191433348d88")
    }

    fn hide_button(&self) -> Cow<'static, str> {
        tr("msg.0a2a4b8377619b34")
    }

    fn collapse_button(&self) -> Cow<'static, str> {
        tr("msg.36c25d9ffcfd800a")
    }

    fn clear_button(&self) -> Cow<'static, str> {
        tr("msg.8965271d3c97c79d")
    }

    fn export_xlsx_button(&self) -> Cow<'static, str> {
        tr("msg.fe3fa97fb1a261fa")
    }

    fn export_xlsx_tooltip(&self) -> Cow<'static, str> {
        tr("msg.a298dfca3a156a7b")
    }

    fn search_hint(&self) -> Cow<'static, str> {
        tr("msg.9d754b964c8a8b8e")
    }

    fn col_full_path(&self) -> Cow<'static, str> {
        tr("msg.fc2c168fa6947fae")
    }

    fn col_created(&self) -> Cow<'static, str> {
        tr("msg.6cf5abc4da1eea57")
    }

    fn col_modified(&self) -> Cow<'static, str> {
        tr("msg.4a215c69782c8292")
    }

    fn col_size(&self) -> Cow<'static, str> {
        tr("msg.572095d4a787920a")
    }

    fn col_actions(&self) -> Cow<'static, str> {
        tr("msg.cad123465b9eec0c")
    }

    fn preview_button(&self) -> Cow<'static, str> {
        tr("msg.f1163738deb523a9")
    }

    fn no_search_matches(&self) -> Cow<'static, str> {
        tr("msg.bb713f90e00cdc05")
    }

    fn deleting_in_secs(&self, rem_secs: f32) -> String {
        let secs = format!("{rem_secs:.1}");
        crate::tr_format!("msg.040cd0c20d188c00", secs = secs)
    }

    fn deleting_permanent_hint(&self, size: &str) -> String {
        crate::tr_format!("msg.e2aebca410b9cd5b", size = size)
    }

    fn cancel_countdown_label(&self, rem_secs: f32) -> String {
        let secs = format!("{rem_secs:.1}");
        crate::tr_format!("msg.dff792810ecbb79f", secs = secs)
    }

    fn confirm_deletion_title(&self) -> Cow<'static, str> {
        tr("msg.bd87e4dad979f12b")
    }

    fn confirm_delete_permanent_prompt(&self) -> Cow<'static, str> {
        tr("msg.f24bb707827f491e")
    }

    fn confirm_delete_trash_prompt(&self) -> Cow<'static, str> {
        tr("msg.56486cbccf8dc85d")
    }

    fn confirm_delete_permanent_note(&self) -> Cow<'static, str> {
        tr("msg.5b5ea5fa9d24ea99")
    }

    fn confirm_delete_trash_note(&self) -> Cow<'static, str> {
        tr("msg.a1061507e2916ee9")
    }

    fn confirm_delete_button(&self) -> Cow<'static, str> {
        tr("msg.3dcf283647dce679")
    }

    // ── Owner Filter ───────────────────────────────────────────────────────
    fn owners_header(&self) -> Cow<'static, str> {
        tr("msg.02a3297362bac937")
    }

    fn show_all_button(&self) -> Cow<'static, str> {
        tr("msg.752358dfef6f28a1")
    }

    fn show_all_owners_tooltip(&self) -> Cow<'static, str> {
        tr("msg.834e71eccf8424d0")
    }

    fn indexing_owners(&self) -> Cow<'static, str> {
        tr("msg.a1212e9fb1df789c")
    }

    fn owners_selected_count(&self, count: usize) -> String {
        crate::tr_format!("msg.c5094154a8279a85", count = count)
    }

    fn owners_all_shown_hint(&self) -> Cow<'static, str> {
        tr("msg.d933128d7c0abaca")
    }

    fn index_owners_button(&self) -> Cow<'static, str> {
        tr("msg.c055f8bf362cc4c0")
    }

    // ── Backup Dialog & Destination Picker ─────────────────────────────────
    fn backup_dialog_title(&self) -> Cow<'static, str> {
        tr("msg.81fc166e7f676f9b")
    }

    fn confirm_backup_title(&self) -> Cow<'static, str> {
        tr("msg.582f85373ee664b4")
    }

    fn backup_selected_summary(&self, count: usize, total_size: &str) -> String {
        crate::tr_format!("msg.ad72726cc0e586d2", count = count, size = total_size)
    }

    fn dest_tab_local_unc(&self) -> Cow<'static, str> {
        tr("msg.9bb2c0d668a66e2c")
    }

    fn dest_tab_saved_connection(&self) -> Cow<'static, str> {
        tr("msg.052c3afa682cb3e3")
    }

    fn dest_folder_label(&self) -> Cow<'static, str> {
        tr("msg.697f3bd57902c05b")
    }

    fn dest_folder_hint(&self) -> Cow<'static, str> {
        tr("msg.f93799df955e5c00")
    }

    fn browse_button(&self) -> Cow<'static, str> {
        tr("msg.904540ec0be6fa41")
    }

    fn browse_tooltip(&self) -> Cow<'static, str> {
        tr("msg.ce03a225d20d0059")
    }

    fn saved_connection_label(&self) -> Cow<'static, str> {
        tr("msg.66eb694ced3c3a63")
    }

    fn no_saved_connections(&self) -> Cow<'static, str> {
        tr("msg.a37cdb2a20ff6ff8")
    }

    fn remote_path_label(&self) -> Cow<'static, str> {
        tr("msg.69d908ac45de7512")
    }

    fn remote_subfolders_label(&self) -> Cow<'static, str> {
        tr("msg.ae4bda21fadf7f28")
    }

    fn remote_inline_password_label(&self) -> Cow<'static, str> {
        tr("msg.ed75531aacd25ed9")
    }

    fn remote_inline_password_note(&self) -> Cow<'static, str> {
        tr("msg.13903cc33e30f471")
    }

    fn network_creds_checkbox(&self) -> Cow<'static, str> {
        tr("msg.ab11acec9d65bd10")
    }

    fn username_label(&self) -> Cow<'static, str> {
        tr("msg.8bd62831c35864dc")
    }

    fn password_label(&self) -> Cow<'static, str> {
        tr("msg.ef0bd3590ecd08e1")
    }

    fn show_password(&self) -> Cow<'static, str> {
        tr("msg.1e5bec3aab1c032c")
    }

    fn hide_password(&self) -> Cow<'static, str> {
        tr("msg.0a2a4b8377619b34")
    }

    fn connect_button(&self) -> Cow<'static, str> {
        tr("msg.36b4c0b07f08c596")
    }

    fn connecting_label(&self) -> Cow<'static, str> {
        tr("msg.e2449ea8e46ec3c3")
    }

    fn backup_mode_label(&self) -> Cow<'static, str> {
        tr("msg.24ec11dbedfca51e")
    }

    fn mode_copy_folder(&self) -> Cow<'static, str> {
        tr("msg.d593d08fcb5c933d")
    }

    fn mode_zip_archive(&self) -> Cow<'static, str> {
        tr("msg.a2e07ed0136af782")
    }

    fn zip_compression_label(&self) -> Cow<'static, str> {
        tr("msg.6f5f2725d94db78b")
    }

    fn zip_level_label(&self, level: ZipCompressionLevel) -> Cow<'static, str> {
        match level {
            ZipCompressionLevel::None => tr("msg.505a7157397d1dc9"),
            ZipCompressionLevel::Weak => tr("msg.4647baf023f68a5e"),
            ZipCompressionLevel::Medium => tr("msg.caaa4fd33008bacd"),
            ZipCompressionLevel::Strong => tr("msg.f0143ba4e2a4a4e7"),
            ZipCompressionLevel::Maximum => tr("msg.53f9c70c65af642a"),
        }
    }

    fn archive_filename_label(&self) -> Cow<'static, str> {
        tr("msg.fd2178702e2e6728")
    }

    fn subfolder_name_label(&self) -> Cow<'static, str> {
        tr("msg.3b6b911ae12503d3")
    }

    fn delete_originals_checkbox(&self) -> Cow<'static, str> {
        tr("msg.cefd1eb01c30be6f")
    }

    fn delete_originals_note(&self) -> Cow<'static, str> {
        tr("msg.21b36e86a5bf2d2d")
    }

    fn continue_button(&self) -> Cow<'static, str> {
        tr("msg.2a98e1d170349b6c")
    }

    fn back_step_button(&self) -> Cow<'static, str> {
        tr("msg.cc3829377b85dd44")
    }

    fn confirm_and_move_button(&self) -> Cow<'static, str> {
        tr("msg.fa4ae6298de8d425")
    }

    fn confirm_and_start_button(&self) -> Cow<'static, str> {
        tr("msg.a5c0d16152736745")
    }

    fn review_confirm_heading(&self) -> Cow<'static, str> {
        tr("msg.56410a33c61d2e3c")
    }

    fn confirm_move_warning(&self) -> Cow<'static, str> {
        tr("msg.5e6759e0d3324127")
    }

    // ── Task Queue & Cancel All Dialog ─────────────────────────────────────
    fn cancel_all_tasks_title(&self) -> Cow<'static, str> {
        tr("msg.445332cc289c6619")
    }

    fn cancel_all_tasks_prompt(&self, count: usize) -> String {
        crate::tr_format!("msg.0e1b8278b7824c64", count = count)
    }

    fn cancel_all_tasks_body(&self) -> Cow<'static, str> {
        tr("msg.cfbd3c99d70e43c5")
    }

    fn continue_tasks_button(&self) -> Cow<'static, str> {
        tr("msg.a42aee58d60a7d2a")
    }

    fn cancel_all_button(&self) -> Cow<'static, str> {
        tr("msg.ec38c8e8f46eccca")
    }

    fn clear_done_button(&self) -> Cow<'static, str> {
        tr("msg.3b9c043a8a203691")
    }

    fn done_close_button(&self) -> Cow<'static, str> {
        tr("msg.3fae35fdf7c520f0")
    }

    fn task_done_badge(&self) -> Cow<'static, str> {
        tr("msg.133be3928eeac211")
    }

    fn tasks_attention_header(&self, errored: usize) -> String {
        crate::tr_format!("msg.c41d0cb4f1251499", errored = errored)
    }

    fn tasks_active_header(&self, active: usize, queued: usize) -> String {
        crate::tr_format!("msg.1677a656ffe54177", active = active, queued = queued)
    }

    fn tasks_completed_header(&self, total: usize) -> String {
        crate::tr_format!("msg.0c22f344e0fa7636", total = total)
    }

    // ── Toasts ─────────────────────────────────────────────────────────────
    fn toast_backup_queued(&self) -> Cow<'static, str> {
        tr("msg.9eebe731e7877af2")
    }

    fn toast_deletion_cancelled(&self) -> Cow<'static, str> {
        tr("msg.966393a78d5e04b0")
    }

    fn toast_no_items_export(&self) -> Cow<'static, str> {
        tr("msg.b7e247e0f43e523e")
    }

    fn toast_exported_items(&self, count: usize, path: &str) -> String {
        crate::tr_format!("msg.407e8ef03c765d60", count = count, path = path)
    }

    // ── Sunburst Under-Donut Hover Readout ─────────────────────────────────
    fn readout_badge_folder(&self) -> Cow<'static, str> {
        tr("msg.27264e513cff809d")
    }

    fn readout_badge_file(&self) -> Cow<'static, str> {
        tr("msg.933f0a704b0269fc")
    }

    fn readout_badge_group(&self) -> Cow<'static, str> {
        tr("msg.51a1baafdc606728")
    }

    fn readout_badge_hidden_space(&self) -> Cow<'static, str> {
        tr("msg.9eb8a2398cc1a5c9")
    }

    fn readout_badge_folder_marked(&self) -> Cow<'static, str> {
        tr("msg.4ca2ad9f757c2f40")
    }

    fn readout_badge_file_marked(&self) -> Cow<'static, str> {
        tr("msg.9075c088559479b2")
    }

    fn readout_badge_folder_protected(&self) -> Cow<'static, str> {
        tr("msg.4f99d12fafb193da")
    }

    fn readout_badge_file_protected(&self) -> Cow<'static, str> {
        tr("msg.f8a4f2697fd3137a")
    }

    fn readout_badge_folder_restricted(&self) -> Cow<'static, str> {
        tr("msg.a8aa66c657e1c982")
    }

    fn readout_badge_file_restricted(&self) -> Cow<'static, str> {
        tr("msg.22fac91e61445f20")
    }

    fn readout_badge_center_prefix(&self, base_badge: &str) -> String {
        crate::tr_format!("msg.674e8c51954542f0", base_badge = base_badge)
    }

    fn readout_hover_to_inspect(&self, size: &str) -> String {
        crate::tr_format!("msg.f6f150d6252dca18", size = size)
    }

    fn readout_click_to_go_up(&self, size: &str) -> String {
        crate::tr_format!("msg.c51900826d43beaa", size = size)
    }

    fn readout_click_to_expand(&self, size: &str, pct: &str) -> String {
        crate::tr_format!("msg.62d0cc0566fe013e", size = size, pct = pct)
    }

    fn readout_folder_counts(&self, size: &str, pct: &str, files: u64, dirs: u64) -> String {
        crate::tr_format!(
            "msg.4ef90b72368aecda",
            size = size,
            pct = pct,
            files = files,
            dirs = dirs
        )
    }

    fn readout_filtered_by_owner(&self, size: &str, pct: &str) -> String {
        crate::tr_format!("msg.caed1e919c8cbadd", size = size, pct = pct)
    }

    fn readout_group_path(&self, path: &str, count: usize) -> String {
        crate::tr_format!("msg.5b16c11a3968f5a4", path = path, count = count)
    }

    fn readout_hidden_space_desc(&self, name: &str) -> String {
        crate::tr_format!("msg.c9441fd695ed992e", name = name)
    }

    fn readout_unaccounted_space(&self) -> Cow<'static, str> {
        tr("msg.71be97def7278ccd")
    }

    fn ctx_add_to_collector(&self) -> Cow<'static, str> {
        tr("msg.50b4731dff181366")
    }

    fn volume_total_label(&self) -> Cow<'static, str> {
        tr("msg.6913fa675844e766")
    }

    fn volume_free_label(&self) -> Cow<'static, str> {
        tr("msg.e12e9dbb8eef0b69")
    }

    fn volume_used_label(&self) -> Cow<'static, str> {
        tr("msg.7475b13d966dc8ee")
    }
}

// ── QUASAR Embedded Troy Window & Protocol Helpers ─────────────────────────

pub fn toolbar_tooltip() -> &'static str {
    crate::i18n::text("msg.e35e569f15419896")
}

pub fn window_title_with_target(target: &str) -> String {
    crate::tr_format!("msg.29526471db5be65c", target = target)
}

pub fn close_active_tasks_title() -> &'static str {
    crate::i18n::text("msg.102c28d90b23ca41")
}

pub fn close_active_tasks_body(count: usize) -> String {
    crate::tr_format!("msg.70572606ef532713", count = count)
}

pub fn close_keep_open_button() -> &'static str {
    crate::i18n::text("msg.417679d45aeb8485")
}

pub fn close_and_cancel_tasks_button() -> &'static str {
    crate::i18n::text("msg.74845c6198cda8d2")
}

pub fn remote_permanent_delete_warning() -> &'static str {
    crate::i18n::text("msg.aa1917384bd877e5")
}

pub fn protected_path_error(path: &str) -> String {
    crate::tr_format!("msg.ed36ec30966e5828", path = path)
}

pub fn policy_blocked_protocol(protocol: &str) -> String {
    crate::tr_format!("msg.8d2b1e90a225913f", protocol = protocol)
}

pub fn protocol_mode_local() -> &'static str {
    crate::i18n::text("msg.978e175f46eaf61f")
}

pub fn protocol_mode_ssh_exec() -> &'static str {
    crate::i18n::text("msg.55cc74438234d27d")
}

pub fn protocol_mode_ssh_compat() -> &'static str {
    crate::i18n::text("msg.27b0ddb989a0a49d")
}

pub fn protocol_mode_sftp_logical() -> &'static str {
    crate::i18n::text("msg.1844a14edc4d4565")
}

pub fn protocol_mode_ftp_mlsd() -> &'static str {
    crate::i18n::text("msg.be73ced5473a63d8")
}

pub fn protocol_mode_ftp_list() -> &'static str {
    crate::i18n::text("msg.6c285ce2a9fc0521")
}

pub fn protocol_mode_s3_parallel() -> &'static str {
    crate::i18n::text("msg.e3172d3ef5083084")
}

pub fn protocol_mode_smb_network() -> &'static str {
    crate::i18n::text("msg.3d5574e8c02a9475")
}

pub fn free_space_unknown() -> &'static str {
    crate::i18n::text("msg.7e2bf9782cba04aa")
}

pub fn archive_storage_warning(storage_class: &str) -> String {
    crate::tr_format!("msg.acaf681fa60f4b02", storage_class = storage_class)
}

pub fn switch_scan_notice(target: &str) -> String {
    crate::tr_format!("msg.c880ab21dcdbf603", target = target)
}

pub fn reveal_in_ssh_explorer() -> &'static str {
    crate::i18n::text("msg.d4cdf9cb0caa5428")
}

pub fn reveal_in_s3_browser() -> &'static str {
    crate::i18n::text("msg.b2032c6fbb506c69")
}


