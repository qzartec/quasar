use super::*;
use resvg::{tiny_skia, usvg};
use std::collections::BTreeMap;
pub const MAX_SVG_BYTES: usize = 2 * 1024 * 1024;
fn css(value: &str) -> Result<()> {
    ensure!(
        value.len() <= 64 * 1024,
        ProtocolPhrase("msg.80b25d5e0466deab")
    );
    let lower = value.to_ascii_lowercase();
    ensure!(
        !value.contains(['\\', '\0'])
            && !lower.contains(['@'])
            && !lower.contains("/*")
            && !lower.contains("expression(")
            && !lower.contains("javascript:"),
        ProtocolPhrase("msg.6306c3e350c2d8a0")
    );
    for declaration in lower.split([';', '}']) {
        let body = declaration.rsplit('{').next().unwrap_or(declaration);
        if let Some((property, _)) = body.split_once(':') {
            ensure!(
                !matches!(property.trim(), "filter" | "mask" | "backdrop-filter"),
                ProtocolPhrase("msg.b3d6a0e1156e9e2b")
            );
        }
    }
    let mut rest = lower.as_str();
    while let Some(start) = rest.find("url(") {
        rest = &rest[start + 4..];
        let (end, tail) = rest
            .split_once(')')
            .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.18c240134ad6ebd0")))?;
        let target = end.trim().trim_matches(['\'', '"']);
        ensure!(
            target.starts_with('#')
                && target.len() > 1
                && target[1..]
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')),
            ProtocolPhrase("msg.2e9fe66b476fb16d")
        );
        rest = tail;
    }
    Ok(())
}
pub fn render_svg(svg: Vec<u8>) -> Result<GeneratedImage> {
    ensure!(
        !svg.is_empty() && svg.len() <= MAX_SVG_BYTES,
        ProtocolPhrase("msg.069c2ca82d279b00")
    );
    let text = std::str::from_utf8(&svg)
        .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.0de6f2b61507db40")))?;
    let lower = text.to_ascii_lowercase();
    ensure!(
        !lower.contains("<!doctype")
            && !lower.contains("<!entity")
            && !lower.contains("<?xml-stylesheet"),
        ProtocolPhrase("msg.5ef14368af430730")
    );
    let document = usvg::roxmltree::Document::parse_with_options(
        text,
        usvg::roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 20_000,
            ..Default::default()
        },
    )
    .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.68b55246e2291cd6")))?;
    ensure!(
        document.root_element().tag_name().name() == "svg"
            && document.root_element().tag_name().namespace() == Some("http://www.w3.org/2000/svg"),
        ProtocolPhrase("msg.b430b9bfd25c3704")
    );
    ensure!(
        !document.descendants().any(|n| n.pi().is_some()),
        ProtocolPhrase("msg.ec411653ed28892e")
    );
    let mut ids = BTreeMap::new();
    let mut uses = Vec::new();
    let mut paths = 0usize;
    let mut has_text = false;
    let mut text_characters = 0usize;
    for node in document.descendants().filter(|node| node.is_element()) {
        ensure!(
            node.ancestors().take(66).count() <= 65,
            ProtocolPhrase("msg.0326e299a7d93036")
        );
        ensure!(
            node.tag_name().namespace() == Some("http://www.w3.org/2000/svg"),
            ProtocolPhrase("msg.5aeb110f7b538489")
        );
        let name = node.tag_name().name();
        ensure!(
            !matches!(
                name,
                "script"
                    | "foreignObject"
                    | "image"
                    | "filter"
                    | "pattern"
                    | "mask"
                    | "animate"
                    | "animateMotion"
                    | "animateTransform"
                    | "set"
                    | "audio"
                    | "video"
            ),
            ProtocolPhrase("msg.49519c01fbf3c845")
        );
        has_text |= matches!(name, "text" | "tspan" | "textPath");
        if matches!(name, "text" | "tspan" | "textPath") {
            text_characters = text_characters.saturating_add(
                node.children()
                    .filter_map(|n| n.text())
                    .map(str::len)
                    .sum::<usize>(),
            );
            ensure!(
                text_characters <= 16 * 1024,
                ProtocolPhrase("msg.d3e88735dfeaf255")
            );
        }
        if let Some(id) = node.attribute("id") {
            ensure!(
                ids.insert(id, node).is_none(),
                ProtocolPhrase("msg.6ceae47caa2f0713")
            );
        }
        if name == "style" {
            let mut sheet = String::new();
            for child in node.children() {
                ensure!(child.is_text(), ProtocolPhrase("msg.6306c3e350c2d8a0"));
                if let Some(chunk) = child.text() {
                    ensure!(
                        sheet.len().saturating_add(chunk.len()) <= 64 * 1024,
                        ProtocolPhrase("msg.80b25d5e0466deab")
                    );
                    sheet.push_str(chunk);
                }
            }
            css(&sheet)?;
        }
        if name == "use" {
            uses.push(node);
        }
        for attribute in node.attributes() {
            ensure!(
                !(attribute.name() == "base"
                    && attribute.namespace() == Some("http://www.w3.org/XML/1998/namespace")),
                ProtocolPhrase("msg.768677a9a646681e")
            );
            let key = attribute.name().to_ascii_lowercase();
            let value = attribute.value();
            ensure!(
                value.len() <= 128 * 1024,
                ProtocolPhrase("msg.55f7612764f60bea")
            );
            ensure!(
                !key.starts_with("on"),
                ProtocolPhrase("msg.f2794e2182016cea")
            );
            if key == "href" {
                ensure!(
                    value.starts_with('#') && value.len() > 1,
                    ProtocolPhrase("msg.505ddeb85b0dcce4")
                );
            }
            if key == "filter" || key == "mask" {
                ensure!(value == "none", ProtocolPhrase("msg.c22dd4865ba5bb69"));
            }
            if key == "style" || value.to_ascii_lowercase().contains("url(") {
                css(value)?;
            }
            if matches!(key.as_str(), "d" | "points") {
                paths = paths
                    .checked_add(value.len())
                    .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.54b14587ae90e41e")))?;
                ensure!(
                    value.len() <= 128 * 1024 && paths <= 512 * 1024,
                    ProtocolPhrase("msg.ee4ae01a0797e942")
                );
            }
        }
    }
    let mut expanded = document.descendants().count();
    for node in uses {
        ensure!(
            node.attributes().filter(|a| a.name() == "href").count() == 1,
            ProtocolPhrase("msg.0a6650a497bcb1b6")
        );
        let href = node
            .attributes()
            .find(|a| a.name() == "href")
            .map(|a| a.value())
            .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.f9593843e94baf71")))?;
        let target = ids
            .get(&href[1..])
            .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.929f5380439f52b2")))?;
        ensure!(
            !target
                .descendants()
                .any(|n| n.is_element() && n.tag_name().name() == "use"),
            ProtocolPhrase("msg.37290e84ee9cf7d2")
        );
        expanded = expanded
            .checked_add(target.descendants().count())
            .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.bd1ba3cea47e3e40")))?;
        ensure!(expanded <= 50_000, ProtocolPhrase("msg.392a3d9a02c21f27"));
    }
    let mut options = usvg::Options::default();
    options.resources_dir = None;
    options.style_sheet = None;
    options.font_family = "DejaVu Sans".into();
    options.image_href_resolver = usvg::ImageHrefResolver {
        resolve_data: Box::new(|_, _, _| None),
        resolve_string: Box::new(|_, _| None),
    };
    options
        .fontdb_mut()
        .load_font_data(include_bytes!("../../../../assets/fonts/DejaVuSans.ttf").to_vec());
    let font = options
        .fontdb
        .faces()
        .next()
        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.54ee1f0edb96da7c")))?
        .id;
    options.font_resolver = usvg::FontResolver {
        select_font: Box::new(move |_, _| Some(font)),
        select_fallback: Box::new(|_, _, _| None),
    };
    let tree = usvg::Tree::from_xmltree(&document, &options)
        .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.eda5c913781b1929")))?;
    let size = tree.size();
    let width = size.width();
    let height = size.height();
    ensure!(
        width.is_finite()
            && height.is_finite()
            && width > 0.
            && height > 0.
            && width <= 16_384.
            && height <= 16_384.,
        ProtocolPhrase("msg.1130791ac37cc9e8")
    );
    let scale = (2048. / width).min(2048. / height).min(1.);
    let w = (width * scale).ceil().max(1.) as u32;
    let h = (height * scale).ceil().max(1.) as u32;
    ensure!(
        u64::from(w) * u64::from(h) <= 4 * 1024 * 1024,
        ProtocolPhrase("msg.4ac3fea5c626e269")
    );
    let mut pixmap = tiny_skia::Pixmap::new(w, h)
        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.c30173304648e037")))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let preview_png = pixmap
        .encode_png()
        .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.043f6c235aa8a55d")))?;
    drop(document);
    Ok(GeneratedImage::Svg {
        svg,
        preview_png,
        preview_warning: has_text.then_some("preview_bundled_font_substitution"),
    })
}


