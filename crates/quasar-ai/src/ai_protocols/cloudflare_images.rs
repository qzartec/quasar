use super::*;
pub(super) fn input(model: &str, image: &ImageRequest) -> Result<Value> {
    ensure!(image.count == 1, crate::i18n::text("msg.8b9485b94056c8f0"));
    let mut value = json!({"prompt":image.prompt});
    let size = image.size.as_deref().filter(|size| *size != "auto");
    let openai = matches!(
        model,
        "openai/gpt-image-2.5-flare"
            | "openai/gpt-image-2"
            | "openai/gpt-image-2.5-sunburst"
            | "openai/gpt-image-1.5"
    );
    let google = matches!(
        model,
        "google/nano-banana"
            | "google/nano-banana-pro"
            | "google/nano-banana-2"
            | "google/nano-banana-2-lite"
            | "google/nano-banana-2.1"
    );
    let xai = matches!(
        model,
        "xai/grok-imagine-image" | "xai/grok-imagine-image-quality" | "xai/grok-imagine-image-2.0"
    );
    let flux2 = matches!(
        model,
        "black-forest-labs/flux-2-max" | "black-forest-labs/flux-2-flex"
    );
    let kontext = matches!(
        model,
        "black-forest-labs/flux-1-kontext-pro" | "black-forest-labs/flux-1-kontext-max"
    );
    if model == "krea/krea-3" {
        ensure!(
            size.is_some_and(|s| matches!(s, "1K" | "2K")),
            crate::i18n::text("msg.fe30268d720679b2")
        );
        value["resolution"] = json!(size.unwrap());
    } else if model == "alibaba/qwen-image-3.0-pro" {
        let size = size.unwrap_or("1024x1024");
        pixel_size(size)?;
        value["size"] = json!(size);
    } else if model == "bytedance/seedream-5-pro" {
        value["watermark"] = json!(false);
        if let Some(size) = size {
            value["size"] = json!(size);
        }
    } else if matches!(
        model,
        "bytedance/seedream-4.5" | "bytedance/seedream-5-lite"
    ) {
        value["sequential_image_generation"] = json!("disabled");
        value["max_images"] = json!(1);
        if let Some(size) = size {
            ensure!(
                if model.ends_with("4.5") {
                    matches!(size, "2K" | "4K")
                } else {
                    matches!(size, "2K" | "3K")
                },
                crate::i18n::text("msg.7e7ed0cd703e95de")
            );
            value["size"] = json!(size);
        }
    } else if let Some(size) = size {
        if openai {
            ensure!(
                if model == "openai/gpt-image-1.5" {
                    matches!(
                        size,
                        "256x256" | "512x512" | "1024x1024" | "1792x1024" | "1024x1792"
                    )
                } else {
                    matches!(size, "1024x1024" | "1024x1536" | "1536x1024")
                },
                crate::i18n::text("msg.ead656e515f688fd")
            );
            value["size"] = json!(size);
        } else if google {
            if matches!(size, "1K" | "2K" | "4K") {
                let field = if matches!(model, "google/nano-banana" | "google/nano-banana-pro") {
                    "image_size"
                } else {
                    "resolution"
                };
                value[field] = json!(size);
            } else {
                ratio(size)?;
                value["aspect_ratio"] = json!(size);
            }
        } else if xai {
            if matches!(size, "1K" | "2K" | "1k" | "2k") {
                value["resolution"] = json!(size.to_ascii_lowercase());
            } else {
                ratio(size)?;
                value["aspect_ratio"] = json!(size);
            }
        } else if model == "black-forest-labs/flux-3-image-klein" {
            if matches!(
                size,
                "768sq" | "1k" | "1.5k" | "2k" | "4k" | "1K" | "2K" | "4K"
            ) {
                value["resolution"] = json!(size.to_ascii_lowercase());
            } else {
                ratio(size)?;
                value["aspect_ratio"] = json!(size);
            }
        } else if flux2 {
            let (w, h) = pixel_size(size)?;
            ensure!(
                w >= 64 && h >= 64,
                crate::i18n::text("msg.161b842c5fdb09a8")
            );
            value["width"] = json!(w);
            value["height"] = json!(h);
        } else if kontext {
            ratio(size)?;
            value["aspect_ratio"] = json!(size);
        } else {
            bail!(crate::i18n::text("msg.6503cce9f8069b8e"));
        }
    }
    if matches!(model, "google/nano-banana-2" | "google/nano-banana-2.1") {
        value["google_search"] = json!(false);
        value["image_search"] = json!(false);
    }
    if !image.attachments.is_empty() {
        let images = image
            .attachments
            .iter()
            .map(|a| a.data_uri())
            .collect::<Vec<_>>();
        if openai {
            value["images"] = json!(images);
        } else if flux2 {
            value["input_images"] = json!(images);
        } else if kontext {
            ensure!(images.len() == 1, crate::i18n::text("msg.f05ab32f60acccbe"));
            value["input_image"] = json!(images[0]);
        } else if google {
            ensure!(images.len() <= 3, crate::i18n::text("msg.70f8a5bb18578ffe"));
            value["image_input"] = json!(images);
        } else if xai {
            let images = images
                .into_iter()
                .map(|url| json!({"url":url,"type":"image_url"}))
                .collect::<Vec<_>>();
            if images.len() == 1 {
                value["image"] = images[0].clone();
            } else {
                value["images"] = json!(images);
            }
        } else if model == "bytedance/seedream-5-pro" {
            value["image"] = json!(images);
        } else if matches!(
            model,
            "bytedance/seedream-4.5" | "bytedance/seedream-5-lite"
        ) {
            value["image_input"] = json!(images);
        } else if model == "black-forest-labs/flux-3-image-klein" {
            value["images"] = json!(images);
        } else {
            bail!(crate::i18n::text("msg.16acc3c8c87fe432"));
        }
    }
    Ok(value)
}
fn pixel_size(size: &str) -> Result<(u32, u32)> {
    let (w, h) = size
        .split_once('x')
        .context(crate::i18n::text("msg.64262692670a742a"))?;
    let w: u32 = w
        .parse()
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.919e6689950f1af1")))?;
    let h: u32 = h
        .parse()
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.0c5357635e7fd9db")))?;
    ensure!(
        w > 0 && h > 0 && w <= 8192 && h <= 8192,
        crate::i18n::text("msg.2b20306f029701ac")
    );
    Ok((w, h))
}
fn ratio(size: &str) -> Result<()> {
    ensure!(
        matches!(
            size,
            "1:1" | "2:3" | "3:2" | "3:4" | "4:3" | "4:5" | "5:4" | "9:16" | "16:9" | "21:9"
        ),
        crate::i18n::text("msg.c7aa5f66f36d06e6")
    );
    Ok(())
}

pub fn owned_input_supported(model: &str) -> bool {
    matches!(
        model,
        "openai/gpt-image-2.5-flare"
            | "openai/gpt-image-2"
            | "openai/gpt-image-2.5-sunburst"
            | "openai/gpt-image-1.5"
            | "google/nano-banana"
            | "google/nano-banana-pro"
            | "google/nano-banana-2"
            | "google/nano-banana-2-lite"
            | "google/nano-banana-2.1"
            | "xai/grok-imagine-image"
            | "xai/grok-imagine-image-quality"
            | "xai/grok-imagine-image-2.0"
            | "black-forest-labs/flux-2-max"
            | "black-forest-labs/flux-2-flex"
            | "black-forest-labs/flux-1-kontext-pro"
            | "black-forest-labs/flux-1-kontext-max"
            | "black-forest-labs/flux-3-image-klein"
            | "bytedance/seedream-5-pro"
            | "bytedance/seedream-4.5"
            | "bytedance/seedream-5-lite"
    )
}


