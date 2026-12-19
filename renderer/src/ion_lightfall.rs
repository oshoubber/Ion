// Ion-specific extension to GPUI 0.3.0. Preserve the same shader workload
// without another window, D3D device, swap chain or CPU bitmap upload.
use super::*;
struct Source {
    vertex: &'static [u8],
    pixel: &'static [u8],
}
static SOURCE: std::sync::OnceLock<Source> = std::sync::OnceLock::new();
static PARAMS: std::sync::Mutex<[f32; 8]> = std::sync::Mutex::new([0.; 8]);
pub fn install_lightfall(vertex: &'static [u8], pixel: &'static [u8]) {
    SOURCE.get_or_init(|| Source { vertex, pixel });
}
pub fn lightfall_params(params: [f32; 8]) {
    *PARAMS.lock().unwrap() = params;
}
pub(super) struct Lightfall {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    constants: ID3D11Buffer,
}
impl Lightfall {
    pub(super) fn new(device: &ID3D11Device) -> Result<Option<Self>> {
        let Some(source) = SOURCE.get() else {
            return Ok(None);
        };
        Ok(Some(Self {
            vertex: create_vertex_shader(device, source.vertex)?,
            pixel: create_fragment_shader(device, source.pixel)?,
            constants: create_constant_buffer::<[f32; 8]>(device)?
                .context("Lightfall constants")?,
        }))
    }
    pub(super) fn draw(&self, ctx: &ID3D11DeviceContext, r: &DirectXResources) -> Result<()> {
        let mut params = *PARAMS.lock().unwrap();
        params[0] = r.viewport.Width;
        params[1] = r.viewport.Height;
        update_buffer(ctx, &self.constants, &[params])?;
        // Draw before GPUI installs its depth, blending and constant buffers.
        unsafe {
            ctx.OMSetRenderTargets(Some(slice::from_ref(&r.render_target_view)), None);
            ctx.RSSetViewports(Some(slice::from_ref(&r.viewport)));
            ctx.RSSetState(None);
            ctx.OMSetBlendState(None, None, u32::MAX);
            ctx.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            );
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            ctx.VSSetShader(&self.vertex, None);
            ctx.PSSetShader(&self.pixel, None);
            ctx.Draw(3, 0);
        }
        Ok(())
    }
}
