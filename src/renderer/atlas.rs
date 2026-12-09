//! Alacritty's row-packed RGBA atlas, adapted to glow and Swash glyph images.
use std::{io, sync::Arc};

use glow::{Context, HasContext};
use swash::scale::{
    Source,
    image::{Content, Image},
};

use super::gpu::{self, Object, Quad};

const ATLAS_SIZE: i32 = 1024;

struct Page {
    tex: Object<glow::Texture>,
    size: i32,
    x: i32,
    y: i32,
    row_height: i32,
}

impl Page {
    fn new(gl: &Arc<Context>, size: i32) -> io::Result<Self> {
        Ok(Self {
            tex: gpu::texture(gl, size, size)?,
            size,
            x: 0,
            y: 0,
            row_height: 0,
        })
    }

    fn reserve(&mut self, w: i32, h: i32) -> Option<[i32; 2]> {
        if w > self.size || h > self.size {
            return None;
        }
        if self.x + w > self.size {
            self.y += self.row_height;
            self.x = 0;
            self.row_height = 0;
        }
        if self.y + h > self.size {
            return None;
        }
        let origin = [self.x, self.y];
        self.x += w;
        self.row_height = self.row_height.max(h);
        Some(origin)
    }
}

pub(super) struct Atlas(Vec<Page>);

impl Atlas {
    pub fn new(gl: &Arc<Context>) -> io::Result<Self> {
        Ok(Self(vec![Page::new(gl, ATLAS_SIZE)?]))
    }

    pub fn texture(&self, page: usize) -> glow::Texture {
        self.0[page].tex.id
    }

    pub fn insert(&mut self, gl: &Arc<Context>, mut image: Image) -> io::Result<Glyph> {
        let placement = image.placement;
        let (w, h) = (placement.width as i32, placement.height as i32);
        let [x, y] = match self.0.last_mut().unwrap().reserve(w, h) {
            Some(origin) => origin,
            None => {
                let mut page = Page::new(gl, ATLAS_SIZE.max(w).max(h))?;
                let origin = page.reserve(w, h).unwrap();
                self.0.push(page);
                origin
            }
        };
        let page = self.0.last().unwrap();
        let color = image.content == Content::Color;
        let data = match image.content {
            Content::Mask => image
                .data
                .into_iter()
                .flat_map(|a| [255, 255, 255, a])
                .collect(),
            Content::Color => {
                // Swash composites layered outlines in premultiplied RGBA. Embedded
                // color bitmaps carry straight alpha, so normalize them on upload.
                if !matches!(image.source, Source::ColorOutline(_)) {
                    for pixel in image.data.as_chunks_mut::<4>().0 {
                        let alpha = u16::from(pixel[3]);
                        for c in &mut pixel[..3] {
                            *c = ((u16::from(*c) * alpha + 127) / 255) as u8;
                        }
                    }
                }
                image.data
            }
            Content::SubpixelMask => unreachable!("the rasterizer requests alpha masks"),
        };
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(page.tex.id));
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                x,
                y,
                w,
                h,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&data)),
            );
        }
        gpu::check_error(gl, "uploading a glyph")?;
        Ok(Glyph {
            page: self.0.len() - 1,
            origin: [x as f32, y as f32],
            atlas_size: page.size as f32,
            offset: [placement.left as f32, -placement.top as f32],
            size: [w as f32, h as f32],
            color,
        })
    }
}

pub(super) struct Glyph {
    pub page: usize,
    origin: [f32; 2],
    atlas_size: f32,
    offset: [f32; 2],
    size: [f32; 2],
    color: bool,
}

impl Glyph {
    pub fn quad(&self, [x, y, w, h]: [f32; 4], baseline: i32, [r, g, b]: [u8; 3]) -> Option<Quad> {
        // Clip bearings and overhangs to the owning grapheme so sparse updates
        // never erase ink belonging to a clean neighbor.
        let left = self.offset[0];
        let top = baseline as f32 + self.offset[1];
        let x0 = left.max(0.);
        let y0 = top.max(0.);
        let width = (left + self.size[0]).min(w) - x0;
        let height = (top + self.size[1]).min(h) - y0;
        if width <= 0. || height <= 0. {
            return None;
        }
        Some(Quad {
            rect: [x + x0, y + y0, width, height],
            uv: [
                self.origin[0] + x0 - left,
                self.origin[1] + y0 - top,
                width,
                height,
            ]
            .map(|n| n / self.atlas_size),
            color: [r, g, b, 255],
            kind: if self.color { 2. } else { 1. },
        })
    }
}
