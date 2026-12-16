use anyhow::{bail, Result};
use eframe::egui::{self, Color32, TextureHandle, TextureOptions};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RgbaRegion {
    pub left: u16,
    pub top: u16,
    pub right: u16,
    pub bottom: u16,
}



struct Tile {
    texture: TextureHandle,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}
pub struct Surface {
    pub width: u16,
    pub height: u16,
    id: String,
    tiles: Vec<Tile>,
}

impl Surface {
    pub fn new(id: String) -> Self {
        Self {
            width: 0,
            height: 0,
            id,
            tiles: Vec::new(),
        }
    }
    pub fn ready(&self) -> bool {
        self.width != 0 && self.height != 0 && !self.tiles.is_empty()
    }

    pub fn update(
        &mut self,
        ctx: &egui::Context,
        width: u16,
        height: u16,
        pixels: &[u32],
    ) -> Result<()> {
        if pixels.len() != usize::from(width) * usize::from(height) {
            bail!(crate::i18n::LocalizedError("msg.248ac87a33766e93"));
        }
        self.replace_pixels(ctx, width, height, |x, y| {
            let pixel = pixels[y * usize::from(width) + x];
            Color32::from_rgb((pixel >> 16) as u8, (pixel >> 8) as u8, pixel as u8)
        })
    }

    fn replace_pixels(
        &mut self,
        ctx: &egui::Context,
        width: u16,
        height: u16,
        pixel: impl Fn(usize, usize) -> Color32,
    ) -> Result<()> {
        let (w, h) = (usize::from(width), usize::from(height));
        if w == 0 || h == 0 || w * h > 64 * 1024 * 1024 {
            bail!(crate::i18n::LocalizedError("msg.248ac87a33766e93"));
        }
        let side = ctx.input(|i| i.max_texture_side).min(4096);
        if side < 64 {
            bail!(crate::i18n::LocalizedError("msg.ed589740562ad5ab"));
        }

        let count = w.div_ceil(side) * h.div_ceil(side);
        let mut images = Vec::new();
        images.try_reserve_exact(count)?;
        self.tiles.try_reserve(count.saturating_sub(self.tiles.len()))?;
        for y in (0..h).step_by(side) {
            for x in (0..w).step_by(side) {
                let tw = (w - x).min(side);
                let th = (h - y).min(side);
                let mut pixels = Vec::new();
                pixels.try_reserve_exact(tw * th)?;
                for row in y..y + th {
                    pixels.extend((x..x + tw).map(|column| pixel(column, row)));
                }
                images.push((x, y, egui::ColorImage { size: [tw, th], pixels }));
            }
        }

        for (index, (x, y, image)) in images.into_iter().enumerate() {
            let [width, height] = image.size;
            if let Some(tile) = self.tiles.get_mut(index) {
                tile.texture.set(image, TextureOptions::LINEAR);
                tile.x = x;
                tile.y = y;
                tile.width = width;
                tile.height = height;
            } else {
                self.tiles.push(Tile {
                    texture: ctx.load_texture(
                        format!("{}-{index}", self.id),
                        image,
                        TextureOptions::LINEAR,
                    ),
                    x,
                    y,
                    width,
                    height,
                });
            }
        }
        self.tiles.truncate(count);
        self.width = width;
        self.height = height;
        Ok(())
    }

    pub fn show(&self, ui: &mut egui::Ui, fit: bool) -> (egui::Response, f32) {
        let natural = egui::vec2(self.width as f32, self.height as f32);
        let scale = if fit && self.ready() {
            let available = ui.available_size().max(egui::Vec2::ZERO);
            (available.x / natural.x).min(available.y / natural.y)
        } else {
            1.0
        };
        self.show_scaled(ui, scale)
    }

    pub fn update_rgba_region(
        &mut self,
        ctx: &egui::Context,
        (width, height): (u16, u16),
        region: RgbaRegion,
        data: &[u8],
    ) -> Result<()> {
        let (left, top, right, bottom) = (
            region.left as usize,
            region.top as usize,
            region.right as usize,
            region.bottom as usize,
        );
        if left >= right
            || top >= bottom
            || right > width as usize
            || bottom > height as usize
            || (right - left)
                .checked_mul(bottom - top)
                .and_then(|n| n.checked_mul(4))
                != Some(data.len())
        {
            bail!(crate::i18n::LocalizedError("msg.248ac87a33766e93"));
        }
        if self.width != width || self.height != height {
            return self.replace_pixels(ctx, width, height, |x, y| {
                if x < left || x >= right || y < top || y >= bottom {
                    return Color32::TRANSPARENT;
                }
                let offset = ((y - top) * (right - left) + x - left) * 4;
                Color32::from_rgba_unmultiplied(
                    data[offset], data[offset + 1], data[offset + 2], data[offset + 3],
                )
            });
        }
        let mut updates = Vec::new();
        updates.try_reserve_exact(self.tiles.len())?;
        for (index, tile) in self.tiles.iter().enumerate() {
            let x0 = left.max(tile.x);
            let y0 = top.max(tile.y);
            let x1 = right.min(tile.x + tile.width);
            let y1 = bottom.min(tile.y + tile.height);
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            let mut pixels = Vec::new();
            pixels.try_reserve_exact((x1 - x0) * (y1 - y0))?;
            for y in y0..y1 {
                let row = ((y - top) * (right - left) + x0 - left) * 4;
                let end = row + (x1 - x0) * 4;
                pixels.extend(data[row..end].chunks_exact(4).map(|rgba| {
                    Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3])
                }));
            }
            let image = egui::ColorImage {
                size: [x1 - x0, y1 - y0],
                pixels,
            };
            updates.push((index, [x0 - tile.x, y0 - tile.y], image));
        }
        for (index, origin, image) in updates {
            self.tiles[index].texture.set_partial(origin, image, TextureOptions::LINEAR);
        }
        Ok(())
    }

    pub fn show_scaled(&self, ui: &mut egui::Ui, scale: f32) -> (egui::Response, f32) {
        let natural = egui::vec2(self.width as f32, self.height as f32);
        let (rect, response) =
            ui.allocate_exact_size(natural * scale, egui::Sense::click_and_drag());
        for tile in &self.tiles {
            ui.painter().image(
                tile.texture.id(),
                egui::Rect::from_min_size(
                    rect.min + egui::vec2(tile.x as f32, tile.y as f32) * scale,
                    egui::vec2(tile.width as f32, tile.height as f32) * scale,
                ),
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        (response, scale)
    }
}


