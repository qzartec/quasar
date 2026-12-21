use anyhow::{ensure, Context, Result};
use base64::Engine;
use eframe::egui;
use quasar_base::agent_protocol::{ScreenshotResponse, SomMarker};
use quasar_base::export_file;
use quasar_base::ui_automation::{UiNode, UiNodeSecurityClass, UiRole};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiInvariantViolationKind {
    EmptyLabel,
    EmptyAutomationId,
    DuplicateAutomationId,
    LeakedSecretValue,
    InvalidBounds,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiInvariantViolation {
    pub kind: UiInvariantViolationKind,
    pub automation_id: String,
    pub detail: String,
}

#[derive(Serialize)]
struct QaSceneTreeBundle<'a> {
    scene_name: &'a str,
    nodes: Vec<UiNode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    markers: Option<&'a [SomMarker]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot_height: Option<u32>,
}

fn is_interactive_role(role: UiRole) -> bool {
    match role {
        UiRole::Button
        | UiRole::IconButton
        | UiRole::MenuButton
        | UiRole::MenuItem
        | UiRole::Tab
        | UiRole::TabClose
        | UiRole::TabPin
        | UiRole::SplitSector
        | UiRole::Checkbox
        | UiRole::Radio
        | UiRole::ComboBox
        | UiRole::TextInput
        | UiRole::SecretInput
        | UiRole::ListItem
        | UiRole::TreeItem
        | UiRole::Terminal
        | UiRole::ServerCard => true,
        UiRole::Window
        | UiRole::Panel
        | UiRole::Toolbar
        | UiRole::List
        | UiRole::Label
        | UiRole::Modal
        | UiRole::StatusBadge => false,
    }
}

fn is_secret_class(security_class: UiNodeSecurityClass) -> bool {
    matches!(
        security_class,
        UiNodeSecurityClass::MaskedSecret | UiNodeSecurityClass::ForbiddenVault
    )
}

fn validate_scene_name(scene_name: &str) -> Result<&str> {
    let trimmed = scene_name.trim();
    ensure!(!trimmed.is_empty(), "scene_name must not be empty");
    ensure!(
        trimmed == scene_name,
        "scene_name must not contain leading or trailing whitespace"
    );
    ensure!(
        trimmed != "." && trimmed != ".." && !trimmed.contains(".."),
        "scene_name must not contain path traversal"
    );
    ensure!(
        trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')),
        "scene_name contains invalid characters"
    );
    Ok(trimmed)
}

fn ensure_non_symlink_dir(path: &Path) -> Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        ensure!(
            meta.is_dir() && !meta.file_type().is_symlink(),
            "destination directory must not be a symlink or regular file"
        );
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                "destination directory must not be a reparse point"
            );
        }
    } else {
        std::fs::create_dir_all(path).with_context(|| format!("create dir {}", path.display()))?;
    }
    Ok(())
}

pub fn audit_ui_tree_invariants(
    nodes: &[UiNode],
    screen_rect: egui::Rect,
) -> Vec<UiInvariantViolation> {
    let mut violations = Vec::new();
    let mut seen_ids: HashSet<(&str, &str)> = HashSet::with_capacity(nodes.len());
    let screen_valid = screen_rect.is_finite() && screen_rect.width() > 0.0 && screen_rect.height() > 0.0;

    for node in nodes {
        let trimmed_id = node.automation_id.trim();
        let interactive = is_interactive_role(node.role);

        if interactive && trimmed_id.is_empty() {
            violations.push(UiInvariantViolation {
                kind: UiInvariantViolationKind::EmptyAutomationId,
                automation_id: String::new(),
                detail: format!("viewport={} role={:?}", node.viewport_key, node.role),
            });
        } else if !trimmed_id.is_empty() && !seen_ids.insert((node.viewport_key.as_str(), trimmed_id))
        {
            violations.push(UiInvariantViolation {
                kind: UiInvariantViolationKind::DuplicateAutomationId,
                automation_id: trimmed_id.to_owned(),
                detail: format!(
                    "viewport={} duplicate automation_id",
                    node.viewport_key
                ),
            });
        }

        if interactive && node.label.trim().is_empty() {
            violations.push(UiInvariantViolation {
                kind: UiInvariantViolationKind::EmptyLabel,
                automation_id: node.automation_id.clone(),
                detail: format!("viewport={} role={:?}", node.viewport_key, node.role),
            });
        }

        if is_secret_class(node.security_class) && node.value.is_some() {
            violations.push(UiInvariantViolation {
                kind: UiInvariantViolationKind::LeakedSecretValue,
                automation_id: node.automation_id.clone(),
                detail: format!(
                    "viewport={} role={:?} security_class={:?}",
                    node.viewport_key, node.role, node.security_class
                ),
            });
        }

        let r = &node.rect;
        let finite = r.x.is_finite()
            && r.y.is_finite()
            && r.width.is_finite()
            && r.height.is_finite();
        let positive = r.width > 0.0 && r.height > 0.0;
        let bounds_ok = if finite && positive {
            let node_rect = egui::Rect::from_min_size(
                egui::pos2(r.x, r.y),
                egui::vec2(r.width, r.height),
            );
            let max_finite = node_rect.max.x.is_finite() && node_rect.max.y.is_finite();
            if !max_finite || !screen_valid {
                false
            } else {
                let overlap = node_rect.intersect(screen_rect);
                overlap.is_finite() && overlap.width() > 0.0 && overlap.height() > 0.0
            }
        } else {
            false
        };

        if !bounds_ok {
            violations.push(UiInvariantViolation {
                kind: UiInvariantViolationKind::InvalidBounds,
                automation_id: node.automation_id.clone(),
                detail: format!(
                    "viewport={} rect=({}, {}, {}, {})",
                    node.viewport_key, r.x, r.y, r.width, r.height
                ),
            });
        }
    }

    violations
}

pub fn export_qa_scene_bundle(
    dir: &Path,
    scene_name: &str,
    nodes: &[UiNode],
    screenshot: Option<&ScreenshotResponse>,
) -> Result<PathBuf> {
    let safe_scene = validate_scene_name(scene_name)?;
    ensure_non_symlink_dir(dir)?;

    let bundle_dir = dir.join(safe_scene);
    ensure_non_symlink_dir(&bundle_dir)?;

    let sanitized_nodes: Vec<UiNode> = nodes
        .iter()
        .map(|node| {
            let mut copy = node.clone();
            if is_secret_class(copy.security_class) {
                copy.value = None;
            }
            copy
        })
        .collect();

    let bundle = QaSceneTreeBundle {
        scene_name: safe_scene,
        nodes: sanitized_nodes,
        markers: screenshot.map(|shot| shot.markers.as_slice()),
        screenshot_width: screenshot.map(|shot| shot.width),
        screenshot_height: screenshot.map(|shot| shot.height),
    };

    let tree_json = serde_json::to_vec_pretty(&bundle).context("serialize ui-tree.json")?;
    let tree_path = bundle_dir.join("ui-tree.json");
    export_file::write_silent(&tree_path, &tree_json)
        .with_context(|| format!("write {}", tree_path.display()))?;

    if let Some(shot) = screenshot {
        ensure!(!shot.png_base64.is_empty(), "screenshot png_base64 is empty");
        let png_bytes = base64::engine::general_purpose::STANDARD
            .decode(shot.png_base64.as_bytes())
            .context("decode screenshot png_base64")?;
        ensure!(!png_bytes.is_empty(), "decoded screenshot PNG is empty");
        let som_path = bundle_dir.join("som.png");
        export_file::write_silent(&som_path, &png_bytes)
            .with_context(|| format!("write {}", som_path.display()))?;
    }

    Ok(bundle_dir)
}


