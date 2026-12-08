use std::{collections::HashMap, io};

use fontdb::{Database, Family, ID, Query, Style, Weight};
use ratatui_core::layout::Size;
use swash::{
    CacheKey, FontRef,
    scale::{Render, ScaleContext, Source, StrikeWith, image::Image},
    shape::ShapeContext,
    text::{
        Codepoint, Script,
        cluster::{CharCluster, Parser, Status, Token},
    },
    zeno::Format,
};

use crate::builtin_font::builtin_glyph;

#[derive(Clone, Copy)]
pub(crate) struct Metrics {
    pub cell: Size,
    pub baseline: i32,
    pub underline: u16,
    pub strikeout: u16,
    pub stroke: u16,
}

impl Metrics {
    fn new(font: FontRef<'_>, px: f32) -> Self {
        let metrics = font.metrics(&[]).scale(px);
        let advance = font
            .glyph_metrics(&[])
            .scale(px)
            .advance_width(font.charmap().map('0'));
        let cell = Size::new(
            advance.round().max(1.) as u16,
            (metrics.ascent + metrics.descent + metrics.leading)
                .ceil()
                .max(1.) as u16,
        );
        let baseline = (metrics.ascent + metrics.leading * 0.5).round() as i32;
        let stroke = (metrics.stroke_size.round() as u16).clamp(1, cell.height);
        let line =
            |offset: f32| ((baseline as f32 - offset).round() as u16).min(cell.height - stroke);
        Self {
            cell,
            baseline,
            stroke,
            underline: line(metrics.underline_offset),
            strikeout: line(metrics.strikeout_offset),
        }
    }
}

pub(crate) struct Fonts {
    db: Database,
    primary: [ID; 4],
    fallback: Vec<ID>,
    keys: HashMap<ID, CacheKey>,
    shape: ShapeContext,
    scale: ScaleContext,
    px: f32,
    pub metrics: Metrics,
}

impl Fonts {
    pub fn new(db: Database, px: f32) -> io::Result<Self> {
        if !px.is_finite() || px <= 0. || px > 1024. {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "font size must be in (0, 1024] physical pixels",
            ));
        }
        let default = db
            .query(&Query {
                families: &[Family::Monospace],
                ..Query::default()
            })
            .or_else(|| db.faces().find(|face| face.monospaced).map(|f| f.id))
            .or_else(|| db.faces().next().map(|f| f.id))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "the font database is empty")
            })?;
        let family = db.face(default).and_then(|face| face.families.first());
        let primary = std::array::from_fn(|variant| {
            let Some((family, _)) = family else {
                return default;
            };
            db.query(&Query {
                families: &[Family::Name(family)],
                weight: if variant & 1 != 0 {
                    Weight::BOLD
                } else {
                    Weight::NORMAL
                },
                style: if variant & 2 != 0 {
                    Style::Italic
                } else {
                    Style::Normal
                },
                ..Query::default()
            })
            .unwrap_or(default)
        });
        let metrics = db
            .with_face_data(primary[0], |data, index| {
                FontRef::from_index(data, index as usize).map(|font| Metrics::new(font, px))
            })
            .flatten()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "cannot read the primary font")
            })?;
        let fallback: Vec<_> = db.faces().map(|f| f.id).collect();
        let keys = fallback.iter().map(|&id| (id, CacheKey::new())).collect();
        Ok(Self {
            db,
            primary,
            fallback,
            keys,
            shape: ShapeContext::new(),
            scale: ScaleContext::new(),
            px,
            metrics,
        })
    }

    fn select(&self, variant: usize, cluster: &mut CharCluster) -> ID {
        let primary = self.primary[variant];
        let mut best = primary;
        for id in std::iter::once(primary)
            .chain(self.fallback.iter().copied().filter(|id| *id != primary))
        {
            let coverage = self
                .db
                .with_face_data(id, |data, index| {
                    let font = FontRef::from_index(data, index as usize)?;
                    let map = font.charmap();
                    Some(cluster.map(|ch| map.map(ch)))
                })
                .flatten();
            match coverage {
                Some(Status::Complete) => return id,
                Some(Status::Keep) => best = id,
                _ => {}
            }
        }
        best
    }

    // Return glyph images with bearings relative to this cell's pen and baseline.
    // The renderer caches the whole shaped cell symbol in its atlas.
    pub fn rasterize(&mut self, text: &str, variant: usize) -> io::Result<Vec<Image>> {
        let mut chars = text.chars();
        if let Some(ch) = chars.next()
            && chars.next().is_none()
            && let Some(image) = builtin_glyph(ch, self.metrics)
        {
            return Ok(vec![image]);
        }
        let script = text
            .chars()
            .map(|ch| ch.script())
            .find(|s| s.is_real())
            .unwrap_or(Script::Latin);
        let tokens = text.char_indices().map(|(i, ch)| Token {
            ch,
            offset: i as u32,
            len: ch.len_utf8() as u8,
            info: ch.into(),
            data: 0,
        });
        let mut parser = Parser::new(script, tokens);
        let mut cluster = CharCluster::new();
        let mut images = Vec::new();
        let mut pen = 0.;
        let mut render = Render::new(&[
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
            Source::Outline,
            Source::Bitmap(StrikeWith::BestFit),
        ]);
        render.format(Format::Alpha);
        while parser.next(&mut cluster) {
            let id = self.select(variant, &mut cluster);
            self.db
                .with_face_data(id, |data, index| {
                    let mut font = FontRef::from_index(data, index as usize)?;
                    // Keep Swash's shape and scale caches valid across fontdb borrows.
                    font.key = self.keys[&id];
                    let mut shaper = self
                        .shape
                        .builder(font)
                        .size(self.px)
                        .script(script)
                        .build();
                    let mut scaler = self.scale.builder(font).size(self.px).hint(true).build();
                    shaper.add_cluster(&cluster);
                    shaper.shape_with(|c| {
                        for g in c.glyphs {
                            if let Some(mut image) = render.render(&mut scaler, g.id)
                                && image.placement.width > 0
                                && image.placement.height > 0
                            {
                                image.placement.left += (pen + g.x).round() as i32;
                                image.placement.top += g.y.round() as i32;
                                images.push(image);
                            }
                            pen += g.advance;
                        }
                    });
                    Some(())
                })
                .flatten()
                .ok_or_else(|| io::Error::other("selected font data is unavailable"))?;
        }
        Ok(images)
    }
}
