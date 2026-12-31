use std::{
    fs::File,
    io::BufWriter,
    path::{Path, PathBuf},
};

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage, RgbaImage};

use crate::crop::{self, Aspect, Corners, DEFAULT_CORNERS, Point};
use crate::detect;

const BG: Color32 = Color32::from_rgb(239, 243, 241);
const PAPER: Color32 = Color32::from_rgb(253, 254, 253);
const INK: Color32 = Color32::from_rgb(24, 40, 37);
const MUTED: Color32 = Color32::from_rgb(77, 99, 93);
const LINE: Color32 = Color32::from_rgb(211, 223, 218);
const ACCENT: Color32 = Color32::from_rgb(17, 96, 78);
const GUIDE: Color32 = Color32::from_rgb(159, 249, 210);
const WELL: Color32 = Color32::from_rgb(27, 42, 40);
const WELL_TEXT: Color32 = Color32::from_rgb(185, 208, 200);
const ERROR: Color32 = Color32::from_rgb(150, 61, 42);
const IMAGE_TYPES: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tiff", "tif"];
const CORNER_NAMES: [&str; 4] = ["top-left", "top-right", "bottom-right", "bottom-left"];

pub struct CropApp {
    photo: Option<Photo>,
    corners: Corners,
    aspect: Aspect,
    preview: Option<egui::TextureHandle>,
    preview_dirty: bool,
    placing: Option<Vec<Point>>,
    dragging: Option<(usize, Vec2)>,
    status: Option<(String, bool)>,
}

struct Photo {
    path: Option<PathBuf>,
    pixels: RgbaImage,
    working: Option<RgbaImage>,
    texture: egui::TextureHandle,
    detected_corners: Option<Corners>,
}

impl Photo {
    fn load(ctx: &egui::Context, path: PathBuf) -> Result<Self, String> {
        let read = || -> image::ImageResult<DynamicImage> {
            let mut decoder = ImageReader::open(&path)?
                .with_guessed_format()?
                .into_decoder()?;
            let orientation = decoder.orientation()?;
            let mut decoded = DynamicImage::from_decoder(decoder)?;
            decoded.apply_orientation(orientation);
            Ok(decoded)
        };
        let pixels = read().map_err(|error| error.to_string())?.into_rgba8();
        Self::from_pixels(ctx, pixels, Some(path))
    }

    fn from_pixels(
        ctx: &egui::Context,
        pixels: RgbaImage,
        path: Option<PathBuf>,
    ) -> Result<Self, String> {
        if pixels.width() < 2 || pixels.height() < 2 {
            return Err("The photo must be at least 2 × 2 pixels.".into());
        }

        let (width, height) = crop::fit_size(pixels.dimensions(), 1920);
        let working = (pixels.dimensions() != (width, height)).then(|| {
            image::imageops::resize(
                &pixels,
                width.max(2),
                height.max(2),
                image::imageops::FilterType::Triangle,
            )
        });
        let working_pixels = working.as_ref().unwrap_or(&pixels);
        let detected_corners = detect::find_corners(working_pixels);
        let texture = ctx.load_texture(
            "original",
            color_image(working_pixels),
            egui::TextureOptions::LINEAR,
        );
        Ok(Self {
            path,
            pixels,
            working,
            texture,
            detected_corners,
        })
    }

    fn folder(&self) -> Option<&Path> {
        self.path.as_deref().and_then(Path::parent)
    }
}

impl CropApp {
    pub fn new(context: &eframe::CreationContext<'_>) -> Self {
        context.egui_ctx.set_theme(egui::Theme::Light);
        context.egui_ctx.global_style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(10.0, 8.0);
            style.spacing.button_padding = egui::vec2(12.0, 6.0);
            style.visuals.override_text_color = Some(INK);
        });
        Self {
            photo: None,
            corners: DEFAULT_CORNERS,
            aspect: Aspect::Auto,
            preview: None,
            preview_dirty: false,
            placing: None,
            dragging: None,
            status: None,
        }
    }

    fn open_picker(&mut self, ctx: &egui::Context) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Open a photo")
            .add_filter("Images", IMAGE_TYPES);
        if let Some(folder) = self.photo.as_ref().and_then(Photo::folder) {
            dialog = dialog.set_directory(folder);
        }
        if let Some(path) = dialog.pick_file() {
            self.open_first(ctx, [path]);
        }
    }

    fn open_first(&mut self, ctx: &egui::Context, paths: impl IntoIterator<Item = PathBuf>) {
        let mut first_error = None;
        for path in paths {
            match Photo::load(ctx, path) {
                Ok(photo) => {
                    self.show_photo(ctx, photo);
                    return;
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        if let Some(error) = first_error {
            self.set_status(format!("Could not open photo. {error}"), true);
        }
    }

    fn paste_photo(&mut self, ctx: &egui::Context) {
        let mut clipboard = match arboard::Clipboard::new() {
            Ok(clipboard) => clipboard,
            Err(error) => {
                self.set_status(format!("Could not open the clipboard. {error}"), true);
                return;
            }
        };
        match clipboard.get_image() {
            Ok(image) => {
                let photo = (|| {
                    let width = u32::try_from(image.width).ok()?;
                    let height = u32::try_from(image.height).ok()?;
                    RgbaImage::from_raw(width, height, image.bytes.into_owned())
                })()
                .ok_or_else(|| "The clipboard image has invalid dimensions.".to_owned())
                .and_then(|pixels| Photo::from_pixels(ctx, pixels, None));
                match photo {
                    Ok(photo) => self.show_photo(ctx, photo),
                    Err(error) => self.set_status(error, true),
                }
            }
            Err(arboard::Error::ContentNotAvailable) => match clipboard.get().file_list() {
                Ok(paths) if !paths.is_empty() => self.open_first(ctx, paths),
                Ok(_) | Err(arboard::Error::ContentNotAvailable) => {
                    self.set_status(
                        "No image on the clipboard. Copy a photo and paste again.".into(),
                        true,
                    );
                }
                Err(error) => {
                    self.set_status(format!("Could not paste from the clipboard. {error}"), true)
                }
            },
            Err(error) => {
                self.set_status(format!("Could not paste from the clipboard. {error}"), true)
            }
        }
    }

    fn show_photo(&mut self, ctx: &egui::Context, photo: Photo) {
        self.photo = Some(photo);
        self.set_corners(DEFAULT_CORNERS);
        self.apply_auto_corners();
        ctx.request_repaint();
    }

    fn save_picker(&mut self) {
        let Some(photo) = self.photo.as_ref() else {
            return;
        };
        if self.placing.is_some() {
            return;
        }

        let stem = photo
            .path
            .as_deref()
            .and_then(Path::file_stem)
            .map_or_else(|| "clipboard".into(), |name| name.to_string_lossy());
        let mut dialog = rfd::FileDialog::new()
            .set_title("Save corrected photo")
            .set_file_name(format!("{stem}-cropped"))
            .add_filter("PNG image", &["png"])
            .add_filter("JPEG image", &["jpg", "jpeg"]);
        if let Some(folder) = photo.folder() {
            dialog = dialog.set_directory(folder);
        }
        let Some(mut path) = dialog.save_file() else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("png");
        }
        let format = match ImageFormat::from_path(&path) {
            Ok(format @ (ImageFormat::Png | ImageFormat::Jpeg)) => format,
            _ => {
                self.set_status("Choose a .png, .jpg, or .jpeg filename.".into(), true);
                return;
            }
        };
        let size = crop::output_size(photo.pixels.dimensions(), self.corners, self.aspect);
        let corrected = crop::rectify(&photo.pixels, self.corners, size);
        match save_image(&corrected, &path, format) {
            Ok(()) => self.set_status(format!("Saved {}", path.display()), false),
            Err(error) => self.set_status(format!("Could not save photo. {error}"), true),
        }
    }

    fn set_status(&mut self, text: String, error: bool) {
        self.status = Some((text, error));
    }

    fn set_corners(&mut self, corners: Corners) {
        self.corners = corners;
        self.placing = None;
        self.dragging = None;
        self.mark_changed();
    }

    fn apply_auto_corners(&mut self) {
        if let Some(corners) = self.photo.as_ref().and_then(|photo| photo.detected_corners) {
            self.set_corners(corners);
            self.set_status(
                "Corners detected. Drag a handle to fine-tune.".into(),
                false,
            );
        } else {
            self.set_status(
                "Could not find four clear edges. Use Set corners or drag the handles.".into(),
                true,
            );
        }
    }

    fn mark_changed(&mut self) {
        self.preview_dirty = true;
        self.status = None;
    }

    fn refresh_preview(&mut self, ctx: &egui::Context) {
        if !self.preview_dirty {
            return;
        }
        if let Some(photo) = &self.photo {
            let source = photo.working.as_ref().unwrap_or(&photo.pixels);
            let output = crop::output_size(photo.pixels.dimensions(), self.corners, self.aspect);
            let size = crop::fit_size(output, 720);
            let image = color_image(&crop::rectify(
                source,
                self.corners,
                (size.0.max(2), size.1.max(2)),
            ));
            if let Some(preview) = &mut self.preview {
                preview.set(image, egui::TextureOptions::LINEAR);
            } else {
                self.preview =
                    Some(ctx.load_texture("corrected", image, egui::TextureOptions::LINEAR));
            }
        }
        self.preview_dirty = false;
    }

    fn source_panel(&mut self, ui: &mut egui::Ui, well_height: f32) -> bool {
        let name = self.photo.as_ref().map(|photo| {
            photo
                .path
                .as_deref()
                .and_then(Path::file_name)
                .map_or_else(|| "Clipboard image".into(), |name| name.to_string_lossy())
        });
        panel_heading(ui, "Original photo", name.as_deref());

        let (well, response) = allocate_well(ui, well_height, Sense::click());
        ui.painter().rect_filled(well, 8.0, WELL);
        if let Some(photo) = &self.photo {
            let rect = paint_texture(ui, well, &photo.texture);
            self.edit_corners(ui, rect);
        } else {
            empty_well(
                ui,
                well,
                "Drop a photo here",
                "Click to browse or press Ctrl+V to paste",
                true,
            );
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                return true;
            }
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.set_min_height(36.0);
            ui.add_enabled_ui(self.photo.is_some(), |ui| {
                if ui.add(secondary_button("Auto detect")).clicked() {
                    self.apply_auto_corners();
                }
                let label = if self.placing.is_some() {
                    "Cancel"
                } else {
                    "Set corners"
                };
                if ui.add(secondary_button(label)).clicked() {
                    self.placing = if self.placing.is_some() {
                        None
                    } else {
                        Some(Vec::with_capacity(4))
                    };
                    self.status = None;
                }
                if ui.add(secondary_button("Reset")).clicked() {
                    self.set_corners(DEFAULT_CORNERS);
                }
            });
        });
        false
    }

    fn result_panel(&mut self, ui: &mut egui::Ui, well_height: f32) {
        let ctx = ui.ctx().clone();
        self.refresh_preview(&ctx);
        let size = self.photo.as_ref().map(|photo| {
            let (w, h) = crop::output_size(photo.pixels.dimensions(), self.corners, self.aspect);
            format!("{w} × {h} px")
        });
        panel_heading(ui, "Corrected preview", size.as_deref());

        let (well, _) = allocate_well(ui, well_height, Sense::hover());
        ui.painter().rect_filled(well, 8.0, WELL);
        if let Some(preview) = &self.preview {
            paint_texture(ui, well, preview);
        } else {
            empty_well(ui, well, "Preview appears here", "", false);
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.set_min_height(36.0);
            ui.add_enabled_ui(self.photo.is_some(), |ui| {
                ui.label(RichText::new("Output shape").color(MUTED));
                let previous = self.aspect;
                egui::ComboBox::from_id_salt("output-shape")
                    .width(115.0)
                    .selected_text(self.aspect.label())
                    .show_ui(ui, |ui| {
                        for aspect in Aspect::ALL {
                            ui.selectable_value(&mut self.aspect, aspect, aspect.label());
                        }
                    });
                if previous != self.aspect {
                    self.mark_changed();
                    ui.ctx().request_repaint();
                }
            });
        });
    }

    fn edit_corners(&mut self, ui: &mut egui::Ui, rect: Rect) {
        if let Some(placing) = &mut self.placing {
            let response = ui
                .interact(rect, ui.scope_id().with("place-corners"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::Crosshair);
            if let Some(pointer) = response
                .interact_pointer_pos()
                .filter(|_| response.clicked())
            {
                placing.push(normalize(rect, pointer));
                if let Ok(corners) = Corners::try_from(placing.as_slice()) {
                    if crop::valid(corners) {
                        self.corners = corners;
                        self.placing = None;
                        self.mark_changed();
                    } else {
                        placing.clear();
                        self.set_status(
                            "Click the four corners clockwise, starting at the top-left.".into(),
                            true,
                        );
                    }
                }
            }
        } else {
            for i in 0..self.corners.len() {
                let center = to_screen(rect, self.corners[i]);
                let response = ui
                    .interact(
                        Rect::from_center_size(center, Vec2::splat(24.0)),
                        ui.scope_id().with(("corner", i)),
                        Sense::drag(),
                    )
                    .on_hover_and_drag_cursor(egui::CursorIcon::Grab);
                if response.drag_started()
                    && let Some(origin) = ui.input(|input| input.pointer.press_origin())
                {
                    self.dragging = Some((i, center - origin));
                }
                if (response.dragged() || response.drag_stopped())
                    && let Some((index, offset)) = self.dragging
                    && index == i
                    && let Some(pointer) = response.interact_pointer_pos()
                {
                    let mut candidate = self.corners;
                    candidate[i] = normalize(rect, pointer + offset);
                    if candidate != self.corners && crop::valid(candidate) {
                        self.corners = candidate;
                        self.mark_changed();
                    }
                }
                if response.drag_stopped() {
                    self.dragging = None;
                }
            }
        }

        let painter = ui.painter();
        let points = self.placing.as_deref().unwrap_or(&self.corners);
        let screen_points: Vec<_> = points.iter().map(|p| to_screen(rect, *p)).collect();
        if self.placing.is_none() {
            painter.add(egui::Shape::closed_line(
                screen_points.clone(),
                Stroke::new(3.5, WELL),
            ));
            painter.add(egui::Shape::closed_line(
                screen_points.clone(),
                Stroke::new(1.5, GUIDE),
            ));
        } else if screen_points.len() > 1 {
            painter.add(egui::Shape::line(
                screen_points.clone(),
                Stroke::new(2.0, GUIDE),
            ));
        }
        for (i, pos) in screen_points.into_iter().enumerate() {
            let radius = if self.dragging.is_some_and(|(active, _)| active == i) {
                8.5
            } else {
                7.0
            };
            painter.circle(pos, radius, GUIDE, Stroke::new(2.0, WELL));
        }
    }

    fn footer(&self, ui: &mut egui::Ui) {
        let (text, color) = if let Some((status, error)) = &self.status {
            (status.clone(), if *error { ERROR } else { ACCENT })
        } else if let Some(points) = &self.placing {
            (
                format!(
                    "Click the {} corner of the card.",
                    CORNER_NAMES[points.len()]
                ),
                ACCENT,
            )
        } else if self.photo.is_some() {
            (
                "Drag the four handles onto the corners of the card or document.".into(),
                MUTED,
            )
        } else {
            ("Open a PNG, JPEG, WebP, BMP, or TIFF photo.".into(), MUTED)
        };
        ui.add(egui::Label::new(RichText::new(text).size(13.0).color(color)).truncate())
            .on_hover_text(
                self.status
                    .as_ref()
                    .map(|(text, _)| text.as_str())
                    .unwrap_or_default(),
            );
    }
}

impl eframe::App for CropApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let (mut open, mut paste, mut save, cancel, dropped_files, hovering_file) =
            ctx.input_mut(|input| {
                (
                    input.consume_key(egui::Modifiers::COMMAND, egui::Key::O),
                    input.consume_key(egui::Modifiers::COMMAND, egui::Key::V)
                        || input.consume_key(egui::Modifiers::NONE, egui::Key::Paste),
                    input.consume_key(egui::Modifiers::COMMAND, egui::Key::S),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                    std::mem::take(&mut input.raw.dropped_files),
                    !input.raw.hovered_files.is_empty(),
                )
            });
        self.open_first(
            &ctx,
            dropped_files.into_iter().map(|file| file.path().to_owned()),
        );
        if cancel && self.placing.take().is_some() {
            self.status = None;
        }

        egui::Frame::new()
            .fill(BG)
            .inner_margin(egui::Margin::same(22))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.horizontal(|ui| {
                    ui.style_mut().spacing.item_spacing.x = 12.0;
                    let (mark, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                    ui.painter().rect_filled(mark, 12.0, ACCENT);
                    card_icon(ui, mark.center(), 25.0, GUIDE, true);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.label(RichText::new("Perspective Crop").size(24.0).strong());
                        ui.label(
                            RichText::new("Straighten cards and documents")
                                .size(13.0)
                                .color(MUTED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let ready = self.photo.is_some() && self.placing.is_none();
                        let save_button = egui::Button::new(
                            RichText::new("Save crop").strong().color(Color32::WHITE),
                        )
                        .fill(ACCENT)
                        .corner_radius(7.0)
                        .min_size(egui::vec2(96.0, 36.0));
                        save |= ui
                            .add_enabled(ready, save_button)
                            .on_hover_text("Save corrected photo (Ctrl+S)")
                            .clicked();
                        paste |= ui
                            .add(secondary_button("Paste photo").min_size(egui::vec2(96.0, 36.0)))
                            .on_hover_text("Paste an image from the clipboard (Ctrl+V)")
                            .clicked();
                        open |= ui
                            .add(secondary_button("Open photo").min_size(egui::vec2(96.0, 36.0)))
                            .on_hover_text("Open a photo (Ctrl+O)")
                            .clicked();
                    });
                });
                ui.add_space(13.0);

                ui.spacing_mut().item_spacing.x = 14.0;
                let well_height = (ui.available_height() - 122.0).max(145.0);
                ui.columns_const(|[left, right]| {
                    panel_frame().show(left, |ui| open |= self.source_panel(ui, well_height));
                    panel_frame().show(right, |ui| self.result_panel(ui, well_height));
                });
                ui.add_space(2.0);
                self.footer(ui);
            });

        if hovering_file {
            paint_drop_target(&ctx);
        }
        if open {
            self.open_picker(&ctx);
        } else if paste {
            self.paste_photo(&ctx);
            ctx.request_repaint();
        } else if save {
            self.save_picker();
            ctx.request_repaint();
        }
    }
}

fn save_image(image: &RgbaImage, path: &Path, format: ImageFormat) -> image::ImageResult<()> {
    if format == ImageFormat::Png {
        return image.save_with_format(path, format);
    }

    // Composite transparency onto white for JPEG.
    let rgb = RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0;
        let alpha = u16::from(a);
        Rgb([r, g, b]
            .map(|channel| ((u16::from(channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8))
    });
    let mut writer = BufWriter::new(File::create(path)?);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, 95).encode_image(&rgb)?;
    std::io::Write::flush(&mut writer)?;
    Ok(())
}

fn color_image(image: &RgbaImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    )
}

fn panel_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(PAPER)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(13.0)
        .inner_margin(egui::Margin::same(14))
}

fn panel_heading(ui: &mut egui::Ui, title: &str, detail: Option<&str>) {
    ui.horizontal(|ui| {
        ui.set_min_height(24.0);
        ui.label(RichText::new(title).size(16.0).strong());
        if let Some(detail) = detail {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(detail).size(12.0).color(MUTED)).truncate())
                    .on_hover_text(detail);
            });
        }
    });
    ui.add_space(2.0);
}

fn secondary_button(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).strong())
        .fill(PAPER)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(7.0)
}

fn allocate_well(ui: &mut egui::Ui, height: f32, sense: Sense) -> (Rect, egui::Response) {
    ui.allocate_exact_size(egui::vec2(ui.available_width(), height), sense)
}

fn paint_drop_target(ctx: &egui::Context) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("photo-drop"),
    ));
    let rect = ctx.content_rect().shrink(6.0);
    painter.rect_filled(rect, 12.0, Color32::from_black_alpha(100));
    painter.rect_stroke(
        rect,
        12.0,
        Stroke::new(2.0, GUIDE),
        egui::StrokeKind::Inside,
    );
    let label = painter.layout_no_wrap(
        "Drop to open photo".into(),
        egui::FontId::proportional(20.0),
        Color32::WHITE,
    );
    let label_rect = Rect::from_center_size(rect.center(), label.size());
    painter.rect_filled(label_rect.expand2(egui::vec2(24.0, 14.0)), 10.0, ACCENT);
    painter.galley(label_rect.min, label, Color32::WHITE);
}

fn paint_texture(ui: &egui::Ui, well: Rect, texture: &egui::TextureHandle) -> Rect {
    let space = well.shrink(13.0).size();
    let size = texture.resolution_vec2();
    let scale = (space.x / size.x).min(space.y / size.y);
    let rect = Rect::from_center_size(well.center(), size * scale);
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    rect
}

fn empty_well(ui: &egui::Ui, well: Rect, title: &str, hint: &str, tilted: bool) {
    let center = well.center();
    let painter = ui.painter();
    let icon_center = center - egui::vec2(0.0, 24.0);
    painter.circle_filled(icon_center, 26.0, Color32::from_rgb(43, 64, 60));
    card_icon(
        ui,
        icon_center,
        27.0,
        if tilted { GUIDE } else { WELL_TEXT },
        tilted,
    );
    painter.text(
        center + egui::vec2(0.0, 18.0),
        egui::Align2::CENTER_CENTER,
        title,
        egui::FontId::proportional(17.0),
        Color32::WHITE,
    );
    if !hint.is_empty() {
        painter.text(
            center + egui::vec2(0.0, 42.0),
            egui::Align2::CENTER_CENTER,
            hint,
            egui::FontId::proportional(13.0),
            WELL_TEXT,
        );
    }
}

fn card_icon(ui: &egui::Ui, center: Pos2, size: f32, color: Color32, tilted: bool) {
    let corners = if tilted {
        [(-0.48, -0.19), (0.37, -0.35), (0.48, 0.22), (-0.34, 0.35)]
    } else {
        [(-0.47, -0.31), (0.47, -0.31), (0.47, 0.31), (-0.47, 0.31)]
    };
    let points = corners.map(|(x, y)| center + egui::vec2(x, y) * size);
    ui.painter().add(egui::Shape::closed_line(
        points.to_vec(),
        Stroke::new(1.5, color),
    ));
    if tilted {
        for point in points {
            ui.painter().circle_filled(point, 2.1, color);
        }
    }
}

fn normalize(rect: Rect, point: Pos2) -> Point {
    Point::new(
        f64::from(((point.x - rect.left()) / rect.width()).clamp(0.0, 1.0)),
        f64::from(((point.y - rect.top()) / rect.height()).clamp(0.0, 1.0)),
    )
}

fn to_screen(rect: Rect, point: Point) -> Pos2 {
    rect.min
        + egui::vec2(
            point.x as f32 * rect.width(),
            point.y as f32 * rect.height(),
        )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use eframe::App;

    use super::*;

    #[derive(Debug)]
    struct DroppedPhoto(PathBuf);

    impl egui::DroppedFile for DroppedPhoto {
        fn path(&self) -> &Path {
            &self.0
        }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            std::fs::read(&self.0).map_err(|error| error.to_string())
        }
    }

    #[test]
    fn dropping_files_opens_the_first_readable_photo_and_shows_its_preview() {
        let ctx = egui::Context::default();
        let mut app = CropApp::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
        let mut frame = eframe::Frame::_new_kittest();
        let path =
            std::env::temp_dir().join(format!("prospective-crop-drop-{}.png", std::process::id()));
        let pixels = RgbaImage::from_pixel(40, 32, image::Rgba([25, 50, 75, 255]));
        pixels.save(&path).unwrap();

        let input = egui::RawInput {
            dropped_files: vec![
                Arc::new(DroppedPhoto(path.with_extension("missing"))),
                Arc::new(DroppedPhoto(path.clone())),
            ],
            ..Default::default()
        };
        ctx.run_ui(input, |ui| app.ui(ui, &mut frame))
            .drop_without_applying_deltas();
        std::fs::remove_file(&path).unwrap();

        let photo = app.photo.unwrap();
        assert_eq!(photo.path, Some(path));
        assert_eq!(photo.pixels, pixels);
        assert!(app.preview.is_some());
    }
}
