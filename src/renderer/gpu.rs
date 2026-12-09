//! Instanced quads, adapted from Alacritty's GLSL3 text renderer (Apache-2.0).
use std::{io, sync::Arc};

use bytemuck::{Pod, Zeroable};
use glow::{Context, HasContext};
use ratatui_core::layout::Size;

// Keep partially constructed GL resources owned, including during shader/link errors.
pub(super) struct Object<T: Copy> {
    pub id: T,
    gl: Arc<Context>,
    delete: unsafe fn(&Context, T),
}

impl<T: Copy> Object<T> {
    fn new(
        gl: &Arc<Context>,
        result: Result<T, String>,
        delete: unsafe fn(&Context, T),
    ) -> io::Result<Self> {
        Ok(Self {
            id: result.map_err(io::Error::other)?,
            gl: gl.clone(),
            delete,
        })
    }
}

impl<T: Copy> Drop for Object<T> {
    fn drop(&mut self) {
        unsafe { (self.delete)(&self.gl, self.id) }
    }
}

pub(super) fn texture(
    gl: &Arc<Context>,
    width: i32,
    height: i32,
) -> io::Result<Object<glow::Texture>> {
    unsafe {
        let tex = Object::new(gl, gl.create_texture(), Context::delete_texture)?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex.id));
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            width,
            height,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(None),
        );
        for param in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, param, glow::NEAREST as i32);
        }
        for param in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, param, glow::CLAMP_TO_EDGE as i32);
        }
        check_error(gl, "allocating texture")?;
        Ok(tex)
    }
}

pub(super) fn check_error(gl: &Context, operation: &str) -> io::Result<()> {
    let error = unsafe { gl.get_error() };
    if error == glow::NO_ERROR {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "GL error {error:#x} while {operation}"
        )))
    }
}

pub(super) struct Surface {
    pub color: Object<glow::Texture>,
    pub fbo: Object<glow::Framebuffer>,
}

impl Surface {
    pub fn new(gl: &Arc<Context>, size: Size) -> io::Result<Self> {
        unsafe {
            let color = texture(gl, size.width.into(), size.height.into())?;
            let fbo = Object::new(gl, gl.create_framebuffer(), Context::delete_framebuffer)?;
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fbo.id));
            gl.framebuffer_texture_2d(
                glow::DRAW_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(color.id),
                0,
            );
            let status = gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER);
            if status == glow::FRAMEBUFFER_COMPLETE {
                gl.disable(glow::SCISSOR_TEST);
                gl.color_mask(true, true, true, true);
                gl.clear_color(0., 0., 0., 1.);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return Err(io::Error::other(format!(
                    "incomplete terminal framebuffer ({status:#x})"
                )));
            }
            Ok(Self { fbo, color })
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Quad {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub color: [u8; 4],
    pub kind: f32,
}

impl Quad {
    pub fn solid(rect: [f32; 4], [r, g, b]: [u8; 3]) -> Self {
        Self {
            rect,
            uv: [0.; 4],
            color: [r, g, b, 255],
            kind: 0.,
        }
    }
}

pub(super) struct Pipeline {
    program: Object<glow::Program>,
    vao: Object<glow::VertexArray>,
    _corners: Object<glow::Buffer>,
    instances: Object<glow::Buffer>,
    dimensions: glow::UniformLocation,
}

impl Pipeline {
    pub fn new(gl: &Arc<Context>) -> io::Result<Self> {
        let version = gl.version();
        let header = if version.is_embedded && version.major >= 3 {
            "#version 300 es\nprecision highp float;\nprecision highp int;\n"
        } else if !version.is_embedded && (version.major, version.minor) >= (3, 3) {
            "#version 330 core\n"
        } else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "requires OpenGL 3.3, OpenGL ES 3.0 or WebGL 2",
            ));
        };
        unsafe {
            let program = Object::new(gl, gl.create_program(), Context::delete_program)?;
            for (stage, body) in [
                (glow::VERTEX_SHADER, include_str!("quad.vert")),
                (glow::FRAGMENT_SHADER, include_str!("quad.frag")),
            ] {
                let shader = Object::new(gl, gl.create_shader(stage), Context::delete_shader)?;
                gl.shader_source(shader.id, &format!("{header}{body}"));
                gl.compile_shader(shader.id);
                if !gl.get_shader_compile_status(shader.id) {
                    return Err(io::Error::other(gl.get_shader_info_log(shader.id)));
                }
                gl.attach_shader(program.id, shader.id);
            }
            gl.link_program(program.id);
            if !gl.get_program_link_status(program.id) {
                return Err(io::Error::other(gl.get_program_info_log(program.id)));
            }
            let dimensions = gl
                .get_uniform_location(program.id, "surfaceSize")
                .ok_or_else(|| io::Error::other("missing surfaceSize uniform"))?;
            let vao = Object::new(gl, gl.create_vertex_array(), Context::delete_vertex_array)?;
            let corners = Object::new(gl, gl.create_buffer(), Context::delete_buffer)?;
            let instances = Object::new(gl, gl.create_buffer(), Context::delete_buffer)?;
            gl.bind_vertex_array(Some(vao.id));
            // WebGL requires an active, per-vertex attribute even for instanced quads.
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(corners.id));
            let vertices: [[f32; 2]; 4] = [[0., 0.], [1., 0.], [0., 1.], [1., 1.]];
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&vertices),
                glow::STATIC_DRAW,
            );
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            gl.enable_vertex_attrib_array(0);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(instances.id));
            for (index, count, ty, normalized, offset) in [
                (1, 4, glow::FLOAT, false, 0),
                (2, 4, glow::FLOAT, false, 16),
                (3, 4, glow::UNSIGNED_BYTE, true, 32),
                (4, 1, glow::FLOAT, false, 36),
            ] {
                gl.vertex_attrib_pointer_f32(
                    index,
                    count,
                    ty,
                    normalized,
                    size_of::<Quad>() as i32,
                    offset,
                );
                gl.enable_vertex_attrib_array(index);
                gl.vertex_attrib_divisor(index, 1);
            }
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            Ok(Self {
                program,
                vao,
                _corners: corners,
                instances,
                dimensions,
            })
        }
    }

    pub fn begin(&self, gl: &Context, size: Size) {
        unsafe {
            gl.viewport(0, 0, size.width.into(), size.height.into());
            for state in [
                glow::SCISSOR_TEST,
                glow::DEPTH_TEST,
                glow::STENCIL_TEST,
                glow::CULL_FACE,
                glow::RASTERIZER_DISCARD,
                glow::SAMPLE_COVERAGE,
                glow::SAMPLE_ALPHA_TO_COVERAGE,
            ] {
                gl.disable(state);
            }
            gl.color_mask(true, true, true, true);
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.use_program(Some(self.program.id));
            gl.uniform_2_f32(
                Some(&self.dimensions),
                size.width.into(),
                size.height.into(),
            );
            gl.bind_vertex_array(Some(self.vao.id));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.instances.id));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_sampler(0, None);
        }
    }

    pub fn draw(&self, gl: &Context, tex: glow::Texture, quads: &[Quad]) {
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            for chunk in quads.chunks(65536) {
                gl.buffer_data_u8_slice(
                    glow::ARRAY_BUFFER,
                    bytemuck::cast_slice(chunk),
                    glow::STREAM_DRAW,
                );
                gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, chunk.len() as i32);
            }
        }
    }
}
