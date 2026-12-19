//! Logotipos originais dos provedores (marcas dos respectivos donos), usados só para identificar cada serviço.
//! `assets/provider-icons.bgra` sai de `scripts/provider-icons.py`: 64x64, BGRA com alpha pré-multiplicado.
use super::*;

const SIDE: usize = 64;
const BYTES: usize = SIDE * SIDE * 4;
static LOGOS: &[u8; 7 * BYTES] = include_bytes!("../../../../assets/provider-icons.bgra");

/// Posição no arquivo. OpenCode e Cursor são de uma cor só, com uma versão para cada tema.
fn logo_index(id: ProviderId, light: bool) -> usize {
    match id {
        ProviderId::Claude => 0,
        ProviderId::Codex => 1,
        ProviderId::OpenCode => 2 + light as usize,
        ProviderId::Cursor => 4 + light as usize,
        ProviderId::Antigravity => 6,
    }
}

/// Reduz (ou amplia) o logotipo para `s`x`s` pela média da área de cada pixel: sem serrilhado e sem borrar.
fn scaled(logo: &[u8], s: usize) -> Vec<u8> {
    // Coordenadas em 1/s de pixel da origem: cada pixel do destino cobre exatamente SIDE unidades por eixo.
    let cover = |d: usize| {
        let (a, b) = (d * SIDE, (d + 1) * SIDE);
        (a / s..b.div_ceil(s)).map(move |i| (i, (b.min((i + 1) * s) - a.max(i * s)) as u32))
    };
    let area = (SIDE * SIDE) as u32;
    let mut out = Vec::with_capacity(s * s * 4);
    for y in 0..s {
        for x in 0..s {
            let mut sum = [0u32; 4];
            for (sy, wy) in cover(y) {
                for (sx, wx) in cover(x) {
                    let p = (sy * SIDE + sx) * 4;
                    for (c, v) in sum.iter_mut().zip(&logo[p..p + 4]) {
                        *c += *v as u32 * wx * wy;
                    }
                }
            }
            out.extend(sum.map(|c| ((c + area / 2) / area) as u8));
        }
    }
    out
}

/// Desenha o logotipo com `s` px de lado a partir de `x`, centralizado na altura `cy`.
pub(super) unsafe fn draw_icon(hdc: HDC, id: ProviderId, x: i32, cy: i32, s: i32, light: bool) {
    if s <= 0 {
        return;
    }
    let start = logo_index(id, light) * BYTES;
    let pixels = scaled(&LOGOS[start..start + BYTES], s as usize);
    let Some((mem, bmp, bits)) = dib(hdc, s, s) else {
        return;
    };
    // SAFETY: `dib` devolveu uma seção de s*s*4 bytes, e `pixels` tem exatamente esse tamanho.
    std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits, pixels.len());
    let old = SelectObject(mem, bmp);
    let _ = AlphaBlend(hdc, x, cy - s / 2, s, s, mem, 0, 0, s, s, PREMULTIPLIED);
    SelectObject(mem, old);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mem);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_has_its_own_logo() {
        let mut seen = std::collections::HashSet::new();
        for id in ProviderId::ALL {
            for light in [false, true] {
                let start = logo_index(id, light) * BYTES;
                let logo = &LOGOS[start..start + BYTES];
                assert!(logo.as_chunks::<4>().0.iter().any(|p| p[3] == 255));
                // Pré-multiplicado: nenhuma cor passa do alpha (senão o AlphaBlend estoura).
                assert!(logo
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[..3].iter().all(|c| *c <= p[3])));
                seen.insert(logo);
            }
        }
        assert_eq!(seen.len(), 7);
    }

    #[test]
    fn scaling_keeps_solid_areas_at_any_size() {
        let solid = [10u8, 20, 30, 255].repeat(SIDE * SIDE);
        for s in [1, 15, 16, 30, 64, 70] {
            let out = scaled(&solid, s);
            assert_eq!(out.len(), s * s * 4);
            assert!(out
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [10, 20, 30, 255]));
        }
    }
}
