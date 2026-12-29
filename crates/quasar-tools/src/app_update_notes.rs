use eframe::egui::{
    self,
    epaint::{Mesh, Vertex},
    Align, Color32, CornerRadius, FontFamily, FontId, Margin, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextFormat, Vec2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Category {
    Feature,
    Fix,
    Performance,
    Security,
    Interface,
    Terminal,
    Network,
    Update,
}

fn has_word(haystack: &str, needle: &str) -> bool {
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| word == needle)
}

impl Category {
    pub(super) fn label(self) -> &'static str {
        let key = match self {
            Self::Feature => "msg.2756fc548ee5d14a",
            Self::Fix => "msg.b39773156ba8cd0a",
            Self::Performance => "msg.c2ccfcfe69c0d165",
            Self::Security => "msg.d90121745924a07f",
            Self::Interface => "msg.d50b4715e854904a",
            Self::Terminal => "msg.48a1ed3c72a13111",
            Self::Network => "msg.1744b96470b51bf3",
            Self::Update => "msg.c94eb8240739797d",
        };
        crate::i18n::text(key)
    }

    pub(super) fn color(self, accent: Color32) -> Color32 {
        match self {
            Self::Feature => accent,
            Self::Fix => Color32::from_rgb(78, 224, 156),
            Self::Performance => Color32::from_rgb(88, 209, 255),
            Self::Security => Color32::from_rgb(255, 179, 71),
            Self::Interface => Color32::from_rgb(185, 142, 255),
            Self::Terminal => Color32::from_rgb(72, 229, 194),
            Self::Network => Color32::from_rgb(100, 168, 255),
            Self::Update => Color32::from_rgb(255, 148, 66),
        }
    }

    fn from_tag(tag: &str) -> Option<Self> {
        match tag.trim().to_ascii_lowercase().as_str() {
            "feat" | "feature" | "new" | "highlight" => Some(Self::Feature),
            "fix" | "bug" | "bugfix" | "stability" => Some(Self::Fix),
            "perf" | "performance" | "speed" => Some(Self::Performance),
            "sec" | "security" | "vault" | "auth" => Some(Self::Security),
            "ui" | "ux" | "design" | "interface" | "theme" => Some(Self::Interface),
            "ssh" | "terminal" | "shell" | "rdp" | "vnc" | "files" => Some(Self::Terminal),
            "net" | "network" | "topology" | "map" | "vpn" => Some(Self::Network),
            "update" | "updater" | "release" | "platform" | "linux" | "windows" | "fedora" => {
                Some(Self::Update)
            }
            _ => None,
        }
    }

    fn from_heading(heading: &str) -> Option<Self> {
        let lower = heading.to_ascii_lowercase();
        if has_word(&lower, "bug")
            || has_word(&lower, "bugs")
            || has_word(&lower, "fix")
            || has_word(&lower, "fixes")
            || lower.contains("bugfix")
            || lower.contains("stability")
            || lower.contains("reliab")
        {
            Some(Self::Fix)
        } else if lower.contains("security") || has_word(&lower, "vault") || has_word(&lower, "auth") {
            Some(Self::Security)
        } else if lower.contains("perf") || lower.contains("speed") || lower.contains("optim") {
            Some(Self::Performance)
        } else if lower.contains("interface")
            || lower.contains("design")
            || lower.contains("appearance")
            || lower.contains("theme")
            || has_word(&lower, "ui")
            || has_word(&lower, "ux")
        {
            Some(Self::Interface)
        } else if lower.contains("network")
            || lower.contains("topology")
            || lower.contains("traceroute")
            || has_word(&lower, "map")
        {
            Some(Self::Network)
        } else if lower.contains("terminal")
            || has_word(&lower, "ssh")
            || has_word(&lower, "sftp")
            || has_word(&lower, "rdp")
            || has_word(&lower, "vnc")
            || lower.contains("file")
        {
            Some(Self::Terminal)
        } else if lower.contains("update")
            || has_word(&lower, "linux")
            || has_word(&lower, "fedora")
            || has_word(&lower, "wayland")
            || has_word(&lower, "windows")
            || lower.contains("platform")
        {
            Some(Self::Update)
        } else if has_word(&lower, "new")
            || lower.contains("feature")
            || lower.contains("highlight")
            || lower.contains("improv")
        {
            Some(Self::Feature)
        } else {
            None
        }
    }

    fn classify_text(title: &str, body: &str) -> Self {
        let title_lower = title.to_ascii_lowercase();
        let combined = format!("{title_lower} {}", body.to_ascii_lowercase());
        if title_lower.contains("security")
            || has_word(&title_lower, "vault")
            || title_lower.contains("password")
            || title_lower.contains("elevation")
            || has_word(&title_lower, "tls")
            || title_lower.contains("encrypt")
        {
            return Self::Security;
        }
        if has_word(&title_lower, "fix")
            || has_word(&title_lower, "fixes")
            || has_word(&title_lower, "fixed")
            || title_lower.contains("stability")
            || title_lower.contains("resilience")
            || title_lower.contains("crash")
            || title_lower.contains("diagnostic")
        {
            return Self::Fix;
        }
        if title_lower.contains("perf")
            || title_lower.contains("faster")
            || title_lower.contains("speed")
            || has_word(&title_lower, "cpu")
            || has_word(&title_lower, "gpu")
            || has_word(&title_lower, "idle")
        {
            return Self::Performance;
        }
        if title_lower.contains("update")
            || title_lower.contains("updater")
            || has_word(&title_lower, "fedora")
            || has_word(&title_lower, "wayland")
            || has_word(&title_lower, "rpm")
        {
            return Self::Update;
        }
        if title_lower.contains("design")
            || title_lower.contains("redesign")
            || title_lower.contains("appearance")
            || title_lower.contains("modal")
            || title_lower.contains("window")
            || title_lower.contains("theme")
            || has_word(&title_lower, "ui")
            || has_word(&title_lower, "ux")
            || title_lower.contains("layout")
        {
            return Self::Interface;
        }
        if title_lower.contains("network")
            || title_lower.contains("topology")
            || title_lower.contains("traceroute")
            || has_word(&title_lower, "ping")
            || has_word(&title_lower, "port")
            || has_word(&title_lower, "ports")
            || has_word(&title_lower, "vpn")
            || has_word(&title_lower, "ipv6")
            || has_word(&title_lower, "map")
        {
            return Self::Network;
        }
        if has_word(&title_lower, "ssh")
            || title_lower.contains("terminal")
            || has_word(&title_lower, "sftp")
            || has_word(&title_lower, "scp")
            || has_word(&title_lower, "rdp")
            || has_word(&title_lower, "vnc")
            || has_word(&title_lower, "ftp")
            || title_lower.contains("explorer")
            || title_lower.contains("editor")
            || title_lower.contains("file")
        {
            return Self::Terminal;
        }
        if title_lower.contains("menu") {
            return Self::Interface;
        }
        if has_word(&combined, "fixed")
            || has_word(&combined, "fix")
            || has_word(&combined, "resolved")
            || combined.contains("stability")
        {
            return Self::Fix;
        }
        if combined.contains("faster")
            || combined.contains("performance")
            || combined.contains("cpu/gpu")
        {
            return Self::Performance;
        }
        if combined.contains("security")
            || combined.contains("sha-256")
            || has_word(&combined, "vault")
            || has_word(&combined, "sudo")
        {
            return Self::Security;
        }
        if combined.contains("network")
            || combined.contains("topology")
            || combined.contains("traceroute")
        {
            return Self::Network;
        }
        if has_word(&combined, "ssh") || combined.contains("terminal") || has_word(&combined, "sftp") {
            return Self::Terminal;
        }
        if combined.contains("update") || has_word(&combined, "dnf5") || has_word(&combined, "rpm") {
            return Self::Update;
        }
        Self::Feature
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FeatureItem {
    pub(super) category: Category,
    pub(super) title: Option<String>,
    pub(super) body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Block {
    GroupHeader {
        title: String,
        category: Category,
    },
    Feature(FeatureItem),
    Paragraph(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ReleaseSection {
    pub(super) version: Option<String>,
    pub(super) lead: Vec<String>,
    pub(super) blocks: Vec<Block>,
    pub(super) sync_notes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ParsedNotes {
    pub(super) sections: Vec<ReleaseSection>,
}

fn strip_explicit_tag(input: &str) -> (Option<Category>, &str) {
    let trimmed = input.trim_start();
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((tag, after)) = rest.split_once(']') {
            if let Some(category) = Category::from_tag(tag) {
                return (Some(category), after.trim_start());
            }
        }
    }
    (None, trimmed)
}

fn split_bold_title(input: &str) -> (Option<String>, String) {
    let trimmed = input.trim();
    if let Some(after_open) = trimmed.strip_prefix("**") {
        if let Some(end) = after_open.find("**") {
            let title = after_open[..end].trim();
            let rest = after_open[end + 2..].trim_start();
            if !title.is_empty() {
                if let Some(body) = rest
                    .strip_prefix(':')
                    .or_else(|| rest.strip_prefix('—'))
                    .or_else(|| rest.strip_prefix('–'))
                    .or_else(|| rest.strip_prefix(" - "))
                {
                    return (Some(title.to_owned()), body.trim().to_owned());
                }
                if rest.is_empty() {
                    return (Some(title.to_owned()), String::new());
                }
            }
        }
    }
    (None, trimmed.to_owned())
}

pub(super) fn parse_release_notes(raw: &str) -> ParsedNotes {
    let mut sections: Vec<ReleaseSection> = Vec::new();
    let mut current: Option<ReleaseSection> = None;
    let mut group_category: Option<Category> = None;

    for raw_line in raw.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(ver) = line.strip_prefix("## ") {
            if let Some(prev) = current.take() {
                sections.push(prev);
            }
            current = Some(ReleaseSection {
                version: Some(ver.trim().to_owned()),
                ..ReleaseSection::default()
            });
            group_category = None;
            continue;
        }
        let section = current.get_or_insert_with(ReleaseSection::default);
        if let Some(heading) = line.strip_prefix("### ") {
            let clean = heading.trim();
            let cat = Category::from_heading(clean).unwrap_or(Category::Feature);
            group_category = Some(cat);
            section.blocks.push(Block::GroupHeader {
                title: clean.to_owned(),
                category: cat,
            });
            continue;
        }
        if let Some(bullet) = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("• "))
        {
            let bullet = bullet.trim();
            if bullet.to_ascii_lowercase().starts_with("synchronized with ") {
                section.sync_notes.push(bullet.to_owned());
                continue;
            }
            let (explicit_cat, content) = strip_explicit_tag(bullet);
            let (title, body) = split_bold_title(content);
            let category = explicit_cat.unwrap_or_else(|| {
                if let Some(gc) = group_category {
                    if gc != Category::Feature {
                        return gc;
                    }
                }
                Category::classify_text(title.as_deref().unwrap_or(""), &body)
            });
            section.blocks.push(Block::Feature(FeatureItem {
                category,
                title,
                body,
            }));
            continue;
        }
        if section.blocks.is_empty() {
            section.lead.push(line.to_owned());
        } else {
            section.blocks.push(Block::Paragraph(line.to_owned()));
        }
    }
    if let Some(last) = current {
        sections.push(last);
    }
    ParsedNotes { sections }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum InlineSpan {
    Plain(String),
    Bold(String),
    Code(String),
    Link(String),
}

pub(super) fn parse_inline_markdown(input: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    let mut buf = String::new();
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut i = 0;

    let flush_plain = |buf: &mut String, spans: &mut Vec<InlineSpan>| {
        if !buf.is_empty() {
            spans.push(InlineSpan::Plain(std::mem::take(buf)));
        }
    };

    while i < len {
        if chars[i] == '`' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '`') {
                let end = i + 1 + rel_end;
                let code: String = chars[i + 1..end].iter().collect();
                if !code.is_empty() {
                    flush_plain(&mut buf, &mut spans);
                    spans.push(InlineSpan::Code(code));
                    i = end + 1;
                    continue;
                }
            }
        }
        if i + 1 < len && chars[i] == '*' && chars[i + 1] == '*' {
            let mut j = i + 2;
            let mut found = None;
            while j + 1 < len {
                if chars[j] == '*' && chars[j + 1] == '*' {
                    found = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(end) = found {
                let bold: String = chars[i + 2..end].iter().collect();
                if !bold.is_empty() {
                    flush_plain(&mut buf, &mut spans);
                    spans.push(InlineSpan::Bold(bold));
                    i = end + 2;
                    continue;
                }
            }
        }
        if chars[i] == '[' {
            if let Some(rel_close) = chars[i + 1..].iter().position(|&c| c == ']') {
                let close = i + 1 + rel_close;
                if close + 1 < len && chars[close + 1] == '(' {
                    if let Some(rel_paren) = chars[close + 2..].iter().position(|&c| c == ')') {
                        let label: String = chars[i + 1..close].iter().collect();
                        if !label.is_empty() {
                            flush_plain(&mut buf, &mut spans);
                            spans.push(InlineSpan::Link(label));
                            i = close + 2 + rel_paren + 1;
                            continue;
                        }
                    }
                }
            }
        }
        buf.push(chars[i]);
        i += 1;
    }
    flush_plain(&mut buf, &mut spans);
    spans
}

fn build_inline_layout(
    text: &str,
    base_size: f32,
    line_height: f32,
    plain_color: Color32,
    bold_color: Color32,
    accent: Color32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let base_fmt = TextFormat {
        font_id: FontId::new(base_size, FontFamily::Proportional),
        color: plain_color,
        line_height: Some(line_height),
        ..Default::default()
    };
    let bold_fmt = TextFormat {
        font_id: FontId::new(base_size, FontFamily::Proportional),
        color: bold_color,
        line_height: Some(line_height),
        ..Default::default()
    };
    let code_fmt = TextFormat {
        font_id: FontId::new((base_size - 1.0).max(11.0), FontFamily::Monospace),
        color: Color32::from_rgb(176, 245, 206),
        background: Color32::from_rgb(20, 36, 27),
        line_height: Some(line_height),
        ..Default::default()
    };
    let link_fmt = TextFormat {
        font_id: FontId::new(base_size, FontFamily::Proportional),
        color: accent,
        line_height: Some(line_height),
        ..Default::default()
    };

    for span in parse_inline_markdown(text) {
        match span {
            InlineSpan::Plain(s) => job.append(&s, 0.0, base_fmt.clone()),
            InlineSpan::Bold(s) => job.append(&s, 0.0, bold_fmt.clone()),
            InlineSpan::Code(s) => job.append(&format!(" {s} "), 0.0, code_fmt.clone()),
            InlineSpan::Link(s) => job.append(&s, 0.0, link_fmt.clone()),
        }
    }
    job
}

fn blend_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

fn bilinear_color(tl: Color32, tr: Color32, br: Color32, bl: Color32, u: f32, v: f32) -> Color32 {
    let top = blend_color(tl, tr, u);
    let bottom = blend_color(bl, br, u);
    blend_color(top, bottom, v)
}

fn rounded_gradient_mesh(
    rect: Rect,
    radius: f32,
    tl: Color32,
    tr: Color32,
    br: Color32,
    bl: Color32,
) -> Mesh {
    let r = radius.min(rect.width() * 0.5).min(rect.height() * 0.5).max(0.0);
    let segs = 6usize;
    let corners = [
        (
            Pos2::new(rect.right() - r, rect.top() + r),
            -std::f32::consts::FRAC_PI_2,
            0.0,
        ),
        (
            Pos2::new(rect.right() - r, rect.bottom() - r),
            0.0,
            std::f32::consts::FRAC_PI_2,
        ),
        (
            Pos2::new(rect.left() + r, rect.bottom() - r),
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::PI,
        ),
        (
            Pos2::new(rect.left() + r, rect.top() + r),
            std::f32::consts::PI,
            std::f32::consts::PI * 1.5,
        ),
    ];

    let uv = egui::epaint::WHITE_UV;
    let w = rect.width().max(1.0);
    let h = rect.height().max(1.0);
    let sample = |pos: Pos2| {
        let u = ((pos.x - rect.left()) / w).clamp(0.0, 1.0);
        let v = ((pos.y - rect.top()) / h).clamp(0.0, 1.0);
        bilinear_color(tl, tr, br, bl, u, v)
    };

    let mut mesh = Mesh::default();
    let center = rect.center();
    mesh.vertices.push(Vertex {
        pos: center,
        uv,
        color: sample(center),
    });

    for (c, a0, a1) in corners {
        for s in 0..=segs {
            let t = s as f32 / segs as f32;
            let angle = a0 + (a1 - a0) * t;
            let pos = Pos2::new(c.x + r * angle.cos(), c.y + r * angle.sin());
            mesh.vertices.push(Vertex {
                pos,
                uv,
                color: sample(pos),
            });
        }
    }

    let ring_len = (mesh.vertices.len() - 1) as u32;
    for i in 0..ring_len {
        let next = if i + 1 == ring_len { 1 } else { i + 2 };
        mesh.indices.extend_from_slice(&[0, i + 1, next]);
    }
    mesh
}

fn format_bytes(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / MIB)
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn paint_hero_emblem(painter: &egui::Painter, rect: Rect, accent: Color32, is_downgrade: bool) {
    let rounding = CornerRadius::same((rect.width() * 0.24).clamp(7.0, 12.0).round() as u8);
    painter.rect_stroke(
        rect.expand(2.5),
        rounding,
        Stroke::new(2.0_f32, accent.gamma_multiply(0.18)),
        StrokeKind::Inside,
    );
    painter.rect(
        rect,
        rounding,
        Color32::from_rgb(13, 27, 19),
        Stroke::new(1.5_f32, accent.gamma_multiply(0.74)),
        StrokeKind::Inside,
    );
    let c = rect.center();
    let r = rect.width() * 0.27;
    let arrow = Stroke::new(2.2_f32, accent);
    painter.line_segment(
        [Pos2::new(c.x, c.y + r * 0.85), Pos2::new(c.x, c.y - r * 0.85)],
        arrow,
    );
    if is_downgrade {
        painter.line_segment(
            [
                Pos2::new(c.x - r * 0.7, c.y + r * 0.12),
                Pos2::new(c.x, c.y + r * 0.88),
            ],
            arrow,
        );
        painter.line_segment(
            [
                Pos2::new(c.x + r * 0.7, c.y + r * 0.12),
                Pos2::new(c.x, c.y + r * 0.88),
            ],
            arrow,
        );
    } else {
        painter.line_segment(
            [
                Pos2::new(c.x - r * 0.7, c.y - r * 0.12),
                Pos2::new(c.x, c.y - r * 0.88),
            ],
            arrow,
        );
        painter.line_segment(
            [
                Pos2::new(c.x + r * 0.7, c.y - r * 0.12),
                Pos2::new(c.x, c.y - r * 0.88),
            ],
            arrow,
        );
    }
    let spark = Pos2::new(c.x + r * 0.92, c.y - r * 0.82);
    let sr = (rect.width() * 0.08).clamp(2.2, 4.0);
    let spark_stroke = Stroke::new(1.4_f32, Color32::from_rgb(240, 255, 224));
    painter.line_segment(
        [Pos2::new(spark.x - sr, spark.y), Pos2::new(spark.x + sr, spark.y)],
        spark_stroke,
    );
    painter.line_segment(
        [Pos2::new(spark.x, spark.y - sr), Pos2::new(spark.x, spark.y + sr)],
        spark_stroke,
    );
}

fn paint_category_icon(painter: &egui::Painter, rect: Rect, category: Category, color: Color32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.34;
    let stroke = Stroke::new(1.7_f32, color);
    match category {
        Category::Feature => {
            let pts = vec![
                Pos2::new(c.x, c.y - r),
                Pos2::new(c.x + r * 0.28, c.y - r * 0.28),
                Pos2::new(c.x + r, c.y),
                Pos2::new(c.x + r * 0.28, c.y + r * 0.28),
                Pos2::new(c.x, c.y + r),
                Pos2::new(c.x - r * 0.28, c.y + r * 0.28),
                Pos2::new(c.x - r, c.y),
                Pos2::new(c.x - r * 0.28, c.y - r * 0.28),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
            painter.circle_filled(Pos2::new(c.x + r * 0.78, c.y - r * 0.72), 1.6, color);
        }
        Category::Fix => {
            painter.circle_stroke(c, r * 0.92, stroke);
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.44, c.y + r * 0.04),
                    Pos2::new(c.x - r * 0.1, c.y + r * 0.42),
                ],
                Stroke::new(1.9_f32, color),
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.1, c.y + r * 0.42),
                    Pos2::new(c.x + r * 0.5, c.y - r * 0.35),
                ],
                Stroke::new(1.9_f32, color),
            );
        }
        Category::Performance => {
            let bolt = vec![
                Pos2::new(c.x + r * 0.18, c.y - r),
                Pos2::new(c.x - r * 0.52, c.y + r * 0.08),
                Pos2::new(c.x + r * 0.02, c.y + r * 0.08),
                Pos2::new(c.x - r * 0.18, c.y + r),
                Pos2::new(c.x + r * 0.52, c.y - r * 0.08),
                Pos2::new(c.x - r * 0.02, c.y - r * 0.08),
            ];
            painter.add(egui::Shape::closed_line(bolt, stroke));
        }
        Category::Security => {
            let shield = vec![
                Pos2::new(c.x, c.y - r),
                Pos2::new(c.x + r * 0.85, c.y - r * 0.55),
                Pos2::new(c.x + r * 0.72, c.y + r * 0.28),
                Pos2::new(c.x, c.y + r),
                Pos2::new(c.x - r * 0.72, c.y + r * 0.28),
                Pos2::new(c.x - r * 0.85, c.y - r * 0.55),
            ];
            painter.add(egui::Shape::closed_line(shield, stroke));
            painter.circle_filled(Pos2::new(c.x, c.y - r * 0.08), r * 0.2, color);
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y + r * 0.06),
                    Pos2::new(c.x, c.y + r * 0.42),
                ],
                stroke,
            );
        }
        Category::Interface => {
            let box_rect = Rect::from_center_size(c, Vec2::splat(r * 1.8));
            painter.rect_stroke(box_rect, CornerRadius::same(3), stroke, StrokeKind::Inside);
            let split_y = box_rect.top() + box_rect.height() * 0.34;
            painter.line_segment(
                [
                    Pos2::new(box_rect.left(), split_y),
                    Pos2::new(box_rect.right(), split_y),
                ],
                stroke,
            );
            let split_x = box_rect.left() + box_rect.width() * 0.42;
            painter.line_segment(
                [
                    Pos2::new(split_x, split_y),
                    Pos2::new(split_x, box_rect.bottom()),
                ],
                stroke,
            );
        }
        Category::Terminal => {
            let box_rect = Rect::from_center_size(c, Vec2::new(r * 1.9, r * 1.55));
            painter.rect_stroke(box_rect, CornerRadius::same(3), stroke, StrokeKind::Inside);
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.56, c.y - r * 0.34),
                    Pos2::new(c.x - r * 0.16, c.y),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.56, c.y + r * 0.34),
                    Pos2::new(c.x - r * 0.16, c.y),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + r * 0.06, c.y + r * 0.32),
                    Pos2::new(c.x + r * 0.58, c.y + r * 0.32),
                ],
                stroke,
            );
        }
        Category::Network => {
            let top = Pos2::new(c.x, c.y - r * 0.72);
            let left = Pos2::new(c.x - r * 0.76, c.y + r * 0.58);
            let right = Pos2::new(c.x + r * 0.76, c.y + r * 0.58);
            let edge = Stroke::new(1.4_f32, color.gamma_multiply(0.8));
            painter.line_segment([top, left], edge);
            painter.line_segment([top, right], edge);
            painter.line_segment([left, right], edge);
            for pt in [top, left, right] {
                painter.circle_filled(pt, r * 0.28, color);
            }
        }
        Category::Update => {
            painter.circle_stroke(c, r * 0.92, stroke);
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y + r * 0.45),
                    Pos2::new(c.x, c.y - r * 0.45),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.38, c.y - r * 0.06),
                    Pos2::new(c.x, c.y - r * 0.46),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + r * 0.38, c.y - r * 0.06),
                    Pos2::new(c.x, c.y - r * 0.46),
                ],
                stroke,
            );
        }
    }
}

fn pill_chip(
    ui: &mut egui::Ui,
    text: &str,
    fg: Color32,
    bg: Color32,
    border: Color32,
    monospace: bool,
    dot: Option<Color32>,
) {
    egui::Frame::NONE
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(u8::MAX))
        .inner_margin(Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 14.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                if let Some(dot_color) = dot {
                    let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 3.0, dot_color);
                }
                let font = if monospace {
                    FontId::new(11.5, FontFamily::Monospace)
                } else {
                    FontId::new(11.0, FontFamily::Proportional)
                };
                ui.add(
                    egui::Label::new(egui::RichText::new(text).font(font).color(fg))
                        .selectable(false),
                );
            });
        });
}

fn show_hero_card(
    ui: &mut egui::Ui,
    target_version: &str,
    current_version: &str,
    size_bytes: u64,
    release_count: usize,
    accent: Color32,
    compact: bool,
    is_downgrade: bool,
) {
    let radius = 12.0;
    let rounding = CornerRadius::same(12);
    let pad_x: i8 = if compact { 14 } else { 18 };
    let pad_y: i8 = if compact { 11 } else { 15 };

    let deco_idx = ui.painter().add(egui::Shape::Noop);

    let frame_response = egui::Frame::NONE
        .corner_radius(rounding)
        .inner_margin(Margin::symmetric(pad_x, pad_y))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let full_w = ui.available_width();
            let emblem_size = if compact { 36.0 } else { 46.0 };
            let show_emblem = full_w >= 340.0;

            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                if show_emblem {
                    let (emblem_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(emblem_size), Sense::hover());
                    paint_hero_emblem(ui.painter(), emblem_rect, accent, is_downgrade);
                }
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = if compact { 4.0 } else { 6.0 };

                    ui.spacing_mut().interact_size.y = 16.0;
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                        let pill_key = if is_downgrade {
                            "msg.1cd2d2a632c0290c"
                        } else {
                            "msg.0983ea89cf163dd4"
                        };
                        pill_chip(
                            ui,
                            crate::i18n::text(pill_key),
                            accent,
                            accent.gamma_multiply(0.14),
                            accent.gamma_multiply(0.48),
                            false,
                            Some(accent),
                        );
                        if release_count > 1 {
                            let count_label = crate::tr_format!(
                                "msg.18e80979c45603dc",
                                count = release_count
                            );
                            pill_chip(
                                ui,
                                &count_label,
                                Color32::from_rgb(206, 236, 214),
                                Color32::from_rgb(18, 34, 24),
                                Color32::from_rgb(44, 78, 56),
                                false,
                                None,
                            );
                        }
                    });

                    let title_size = if compact { 17.5 } else { 20.5 };
                    let heading = if is_downgrade {
                        crate::tr_format!("msg.59c14fad31c0853d", version = target_version)
                    } else {
                        crate::tr_format!("msg.46ca806fb2b8ea75", version = target_version)
                    };
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(heading)
                                .font(FontId::new(title_size, FontFamily::Proportional))
                                .color(Color32::from_rgb(245, 252, 246)),
                        )
                        .wrap(),
                    );

                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                        let mut ver_job = egui::text::LayoutJob::default();
                        let mono = FontId::new(11.5, FontFamily::Monospace);
                        ver_job.append(
                            &format!("v{}", current_version.trim_start_matches('v')),
                            0.0,
                            TextFormat::simple(mono.clone(), Color32::from_rgb(142, 168, 150)),
                        );
                        ver_job.append("  →  ", 0.0, TextFormat::simple(mono.clone(), accent));
                        ver_job.append(
                            &format!("v{}", target_version.trim_start_matches('v')),
                            0.0,
                            TextFormat::simple(mono, Color32::from_rgb(240, 250, 242)),
                        );
                        egui::Frame::NONE
                            .fill(Color32::from_rgb(9, 15, 11))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(34, 56, 42)))
                            .corner_radius(CornerRadius::same(u8::MAX))
                            .inner_margin(Margin::symmetric(9, 3))
                            .show(ui, |ui| {
                                ui.spacing_mut().interact_size.y = 14.0;
                                ui.horizontal(|ui| {
                                    ui.add(egui::Label::new(ver_job).selectable(false));
                                });
                            });

                        if size_bytes > 0 {
                            pill_chip(
                                ui,
                                &format_bytes(size_bytes),
                                Color32::from_rgb(176, 200, 184),
                                Color32::from_rgb(13, 21, 16),
                                Color32::from_rgb(34, 54, 41),
                                true,
                                None,
                            );
                        }

                        #[cfg(windows)]
                        let platform_tag = "Windows x64";
                        #[cfg(not(windows))]
                        let platform_tag = if env!("QUASAR_RELEASE_VERSION").contains(".fc") {
                            "Fedora Linux x86_64"
                        } else {
                            "Linux x86_64"
                        };
                        pill_chip(
                            ui,
                            platform_tag,
                            Color32::from_rgb(154, 180, 164),
                            Color32::from_rgb(13, 21, 16),
                            Color32::from_rgb(34, 54, 41),
                            false,
                            None,
                        );
                    });
                });
            });
        });

    let rect = frame_response.response.rect;
    let border_col = blend_color(Color32::from_rgb(36, 62, 45), accent, 0.28);
    let tl = Color32::from_rgb(15, 32, 22);
    let tr = blend_color(Color32::from_rgb(13, 25, 18), accent, 0.17);
    let br = Color32::from_rgb(10, 18, 13);
    let bl = Color32::from_rgb(8, 14, 10);

    let mut deco_shapes = Vec::new();
    if rect.width() > 4.0 && rect.height() > 4.0 {
        deco_shapes.push(egui::Shape::mesh(rounded_gradient_mesh(
            rect, radius, tl, tr, br, bl,
        )));
    }

    if rect.width() >= 420.0 {
        let anchor = Pos2::new(rect.right() - 28.0, rect.top() + 26.0);
        let p1 = Pos2::new(anchor.x - 58.0, anchor.y + 8.0);
        let p2 = Pos2::new(anchor.x - 16.0, anchor.y - 4.0);
        let p3 = Pos2::new(anchor.x - 32.0, anchor.y + 36.0);
        let p4 = Pos2::new(anchor.x - 84.0, anchor.y + 28.0);
        let line_col = accent.gamma_multiply(0.14);
        deco_shapes.push(egui::Shape::line_segment([p1, p2], Stroke::new(1.0_f32, line_col)));
        deco_shapes.push(egui::Shape::line_segment([p2, p3], Stroke::new(1.0_f32, line_col)));
        deco_shapes.push(egui::Shape::line_segment([p1, p3], Stroke::new(1.0_f32, line_col)));
        deco_shapes.push(egui::Shape::line_segment([p4, p1], Stroke::new(1.0_f32, line_col)));
        for (pt, rad) in [(p1, 2.2), (p2, 2.8), (p3, 2.0), (p4, 1.7)] {
            deco_shapes.push(egui::Shape::circle_filled(
                pt,
                rad,
                accent.gamma_multiply(0.28),
            ));
        }
    }

    deco_shapes.push(egui::Shape::rect_stroke(
        rect,
        rounding,
        Stroke::new(1.0_f32, border_col),
        StrokeKind::Inside,
    ));
    deco_shapes.push(egui::Shape::line_segment(
        [
            Pos2::new(rect.left() + 14.0, rect.top() + 1.0),
            Pos2::new(rect.right() - 14.0, rect.top() + 1.0),
        ],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 18)),
    ));
    ui.painter().set(deco_idx, egui::Shape::Vec(deco_shapes));
}

fn render_version_header(ui: &mut egui::Ui, version: &str, is_latest: bool, accent: Color32) {
    ui.add_space(4.0);
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 20.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let clean = version.trim_start_matches('v');
            let label = format!("v{clean}");
            let pill_fg = if is_latest {
                accent
            } else {
                Color32::from_rgb(196, 218, 202)
            };
            let pill_bg = if is_latest {
                accent.gamma_multiply(0.14)
            } else {
                Color32::from_rgb(15, 24, 19)
            };
            let pill_border = if is_latest {
                accent.gamma_multiply(0.55)
            } else {
                Color32::from_rgb(42, 66, 50)
            };
            pill_chip(ui, &label, pill_fg, pill_bg, pill_border, true, None);
            if is_latest {
                pill_chip(
                    ui,
                    crate::i18n::text("msg.37343a4b21124bf6"),
                    Color32::from_rgb(10, 18, 12),
                    accent,
                    accent,
                    false,
                    None,
                );
            }
            let avail = ui.available_width();
            if avail > 16.0 {
                let (line_rect, _) = ui.allocate_exact_size(Vec2::new(avail, 20.0), Sense::hover());
                let y = line_rect.center().y;
                let rule_col = if is_latest {
                    accent.gamma_multiply(0.32)
                } else {
                    Color32::from_rgb(32, 50, 39)
                };
                ui.painter().line_segment(
                    [Pos2::new(line_rect.left(), y), Pos2::new(line_rect.right(), y)],
                    Stroke::new(1.0_f32, rule_col),
                );
            }
        });
    });
    ui.add_space(2.0);
}

fn render_group_header(ui: &mut egui::Ui, title: &str, category: Category, accent: Color32) {
    ui.add_space(4.0);
    let col = category.color(accent);
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 18.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
            ui.painter().circle_filled(dot_rect.center(), 3.2, col);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(title)
                        .font(FontId::new(13.0, FontFamily::Proportional))
                        .color(blend_color(Color32::from_rgb(232, 242, 234), col, 0.45)),
                )
                .wrap(),
            );
        });
    });
    ui.add_space(1.0);
}

fn render_feature_card(ui: &mut egui::Ui, item: &FeatureItem, accent: Color32) {
    let cat_color = item.category.color(accent);
    let rounding = CornerRadius::same(10);
    let card_bg_idx = ui.painter().add(egui::Shape::Noop);
    let narrow = ui.available_width() < 340.0;

    let frame = egui::Frame::NONE
        .corner_radius(rounding)
        .inner_margin(Margin {
            left: if narrow { 14 } else { 16 },
            right: 14,
            top: 11,
            bottom: 11,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if narrow {
                ui.scope(|ui| {
                    ui.spacing_mut().interact_size.y = 20.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (icon_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                        ui.painter().rect(
                            icon_rect,
                            CornerRadius::same(6),
                            cat_color.gamma_multiply(0.14),
                            Stroke::new(1.0_f32, cat_color.gamma_multiply(0.38)),
                            StrokeKind::Inside,
                        );
                        paint_category_icon(ui.painter(), icon_rect, item.category, cat_color);
                        pill_chip(
                            ui,
                            item.category.label(),
                            cat_color,
                            cat_color.gamma_multiply(0.12),
                            cat_color.gamma_multiply(0.36),
                            false,
                            None,
                        );
                    });
                });
                ui.add_space(5.0);
                render_feature_copy(ui, item, accent, false, cat_color);
            } else {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                    ui.painter().rect(
                        icon_rect,
                        CornerRadius::same(8),
                        cat_color.gamma_multiply(0.13),
                        Stroke::new(1.0_f32, cat_color.gamma_multiply(0.36)),
                        StrokeKind::Inside,
                    );
                    paint_category_icon(ui.painter(), icon_rect, item.category, cat_color);
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.spacing_mut().interact_size.y = 18.0;
                        render_feature_copy(ui, item, accent, true, cat_color);
                    });
                });
            }
        });

    let rect = frame.response.rect;
    let visible_rect = rect.intersect(ui.clip_rect());
    let hovered = visible_rect.is_positive() && ui.rect_contains_pointer(visible_rect);
    let fill = if hovered {
        Color32::from_rgb(16, 25, 19)
    } else {
        Color32::from_rgb(12, 18, 14)
    };
    let border = if hovered {
        blend_color(Color32::from_rgb(38, 62, 46), cat_color, 0.35)
    } else {
        Color32::from_rgb(26, 42, 32)
    };

    let bar_inset = (rect.height() * 0.16).clamp(6.0, 12.0);
    let bar_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 3.0, rect.top() + bar_inset),
        Pos2::new(rect.left() + 6.0, rect.bottom() - bar_inset),
    );
    ui.painter().set(
        card_bg_idx,
        egui::Shape::Vec(vec![
            egui::Shape::rect_filled(rect, rounding, fill),
            egui::Shape::rect_stroke(rect, rounding, Stroke::new(1.0_f32, border), StrokeKind::Inside),
            egui::Shape::rect_filled(bar_rect, CornerRadius::same(2), cat_color.gamma_multiply(0.85)),
        ]),
    );
}

fn render_feature_copy(
    ui: &mut egui::Ui,
    item: &FeatureItem,
    accent: Color32,
    show_badge: bool,
    cat_color: Color32,
) {
    let badge_text = item.category.label();
    if let Some(title) = &item.title {
        if show_badge {
            let badge_galley = ui.painter().layout_no_wrap(
                badge_text.to_owned(),
                FontId::new(11.0, FontFamily::Proportional),
                cat_color,
            );
            let badge_w = badge_galley.size().x + 22.0;
            let avail = ui.available_width();
            if avail >= badge_w + 140.0 {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let title_w = (avail - badge_w - 8.0).max(100.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(title_w, 0.0),
                        egui::Layout::top_down(Align::Min),
                        |ui| {
                            let job = build_inline_layout(
                                title,
                                15.0,
                                21.0,
                                Color32::from_rgb(244, 252, 245),
                                Color32::WHITE,
                                accent,
                            );
                            ui.add(egui::Label::new(job).wrap());
                        },
                    );
                    ui.with_layout(egui::Layout::right_to_left(Align::Min), |ui| {
                        pill_chip(
                            ui,
                            badge_text,
                            cat_color,
                            cat_color.gamma_multiply(0.12),
                            cat_color.gamma_multiply(0.36),
                            false,
                            None,
                        );
                    });
                });
            } else {
                pill_chip(
                    ui,
                    badge_text,
                    cat_color,
                    cat_color.gamma_multiply(0.12),
                    cat_color.gamma_multiply(0.36),
                    false,
                    None,
                );
                let job = build_inline_layout(
                    title,
                    15.0,
                    21.0,
                    Color32::from_rgb(244, 252, 245),
                    Color32::WHITE,
                    accent,
                );
                ui.add(egui::Label::new(job).wrap());
            }
        } else {
            let job = build_inline_layout(
                title,
                15.0,
                21.0,
                Color32::from_rgb(244, 252, 245),
                Color32::WHITE,
                accent,
            );
            ui.add(egui::Label::new(job).wrap());
        }
        if !item.body.is_empty() {
            let body_job = build_inline_layout(
                &item.body,
                13.5,
                20.0,
                Color32::from_rgb(184, 200, 188),
                Color32::from_rgb(236, 246, 238),
                accent,
            );
            ui.add(egui::Label::new(body_job).wrap());
        }
    } else if !item.body.is_empty() {
        if show_badge {
            let badge_galley = ui.painter().layout_no_wrap(
                badge_text.to_owned(),
                FontId::new(11.0, FontFamily::Proportional),
                cat_color,
            );
            let badge_w = badge_galley.size().x + 22.0;
            let avail = ui.available_width();
            if avail >= badge_w + 140.0 {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let body_w = (avail - badge_w - 8.0).max(100.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(body_w, 0.0),
                        egui::Layout::top_down(Align::Min),
                        |ui| {
                            let body_job = build_inline_layout(
                                &item.body,
                                14.0,
                                20.5,
                                Color32::from_rgb(218, 232, 221),
                                Color32::from_rgb(245, 252, 246),
                                accent,
                            );
                            ui.add(egui::Label::new(body_job).wrap());
                        },
                    );
                    ui.with_layout(egui::Layout::right_to_left(Align::Min), |ui| {
                        pill_chip(
                            ui,
                            badge_text,
                            cat_color,
                            cat_color.gamma_multiply(0.12),
                            cat_color.gamma_multiply(0.36),
                            false,
                            None,
                        );
                    });
                });
            } else {
                pill_chip(
                    ui,
                    badge_text,
                    cat_color,
                    cat_color.gamma_multiply(0.12),
                    cat_color.gamma_multiply(0.36),
                    false,
                    None,
                );
                let body_job = build_inline_layout(
                    &item.body,
                    14.0,
                    20.5,
                    Color32::from_rgb(218, 232, 221),
                    Color32::from_rgb(245, 252, 246),
                    accent,
                );
                ui.add(egui::Label::new(body_job).wrap());
            }
        } else {
            let body_job = build_inline_layout(
                &item.body,
                14.0,
                20.5,
                Color32::from_rgb(218, 232, 221),
                Color32::from_rgb(245, 252, 246),
                accent,
            );
            ui.add(egui::Label::new(body_job).wrap());
        }
    }
}

pub(super) fn show_release_notes_view(
    ui: &mut egui::Ui,
    target_version: &str,
    current_version: &str,
    size_bytes: u64,
    notes: &str,
    footer_reserve: f32,
    is_downgrade: bool,
) {
    let accent = if is_downgrade {
        Color32::from_rgb(255, 168, 58)
    } else {
        ui.visuals().hyperlink_color
    };
    let parsed = parse_release_notes(notes);
    let release_count = parsed
        .sections
        .iter()
        .filter(|s| s.version.is_some())
        .count()
        .max(1);
    let compact_hero = ui.available_height() < 390.0 || ui.available_width() < 460.0;

    show_hero_card(
        ui,
        target_version,
        current_version,
        size_bytes,
        release_count,
        accent,
        compact_hero,
        is_downgrade,
    );
    ui.add_space(10.0);

    ui.spacing_mut().scroll.floating = false;
    let scroll_h = (ui.available_height() - footer_reserve).max(110.0);
    egui::ScrollArea::vertical()
        .id_salt("quasar-update-release-notes")
        .auto_shrink([false, false])
        .min_scrolled_height(scroll_h)
        .max_height(scroll_h)
        .show(ui, |ui| {
            ui.set_width((ui.available_width() - 8.0).max(120.0));
            ui.spacing_mut().item_spacing.y = 8.0;

            if parsed.sections.is_empty() {
                egui::Frame::NONE
                    .fill(Color32::from_rgb(12, 18, 14))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(28, 44, 34)))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(16, 18))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(crate::i18n::text("msg.71ff47b9c27790ae"))
                                    .font(FontId::new(14.0, FontFamily::Proportional))
                                    .color(Color32::from_rgb(174, 192, 180)),
                            )
                            .wrap(),
                        );
                    });
                return;
            }

            let multi_release = parsed.sections.len() > 1;
            for (sec_idx, section) in parsed.sections.iter().enumerate() {
                if let Some(ver) = &section.version {
                    if sec_idx > 0 {
                        ui.add_space(6.0);
                    }
                    render_version_header(ui, ver, sec_idx == 0 && multi_release, accent);
                }

                for paragraph in &section.lead {
                    egui::Frame::NONE
                        .fill(Color32::from_rgb(13, 21, 16))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 50, 38)))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let job = build_inline_layout(
                                paragraph,
                                14.0,
                                21.0,
                                Color32::from_rgb(212, 228, 216),
                                Color32::from_rgb(245, 252, 246),
                                accent,
                            );
                            ui.add(egui::Label::new(job).wrap());
                        });
                }

                for block in &section.blocks {
                    match block {
                        Block::GroupHeader { title, category } => {
                            render_group_header(ui, title, *category, accent);
                        }
                        Block::Feature(item) => {
                            render_feature_card(ui, item, accent);
                        }
                        Block::Paragraph(text) => {
                            let job = build_inline_layout(
                                text,
                                13.5,
                                20.0,
                                Color32::from_rgb(184, 200, 188),
                                Color32::from_rgb(236, 246, 238),
                                accent,
                            );
                            ui.add(egui::Label::new(job).wrap());
                        }
                    }
                }

                for sync_note in &section.sync_notes {
                    ui.scope(|ui| {
                        ui.spacing_mut().interact_size.y = 16.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let (dot_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                            ui.painter().circle_stroke(
                                dot_rect.center(),
                                3.5,
                                Stroke::new(1.2_f32, Color32::from_rgb(112, 140, 122)),
                            );
                            let sync_job = build_inline_layout(
                                sync_note,
                                12.0,
                                17.0,
                                Color32::from_rgb(122, 146, 130),
                                Color32::from_rgb(168, 194, 176),
                                accent,
                            );
                            ui.add(egui::Label::new(sync_job).wrap());
                        });
                    });
                }
            }
            ui.add_space(4.0);
        });
}


