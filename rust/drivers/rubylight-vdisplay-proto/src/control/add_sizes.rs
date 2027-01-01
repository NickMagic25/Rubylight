//! The create request with the player's own sizes (`IOCTL_ADD_SIZES`).
//!
//! Part of Rubylight's virtual display control plane, based on punktfunk's `pf-driver-proto`
//! by Enrico Bühler (unom), MIT OR Apache-2.0 (<https://github.com/unom/punktfunk>).

use super::{AddPairRequest, AddRequest, Reader, WireError, Writer};
use crate::own_sizes::{MAX_OWN_SIZES, OwnSize};

/// [`super::IOCTL_ADD_SIZES`] input: an [`AddRequest`] byte for byte, the other size of an
/// [`AddPairRequest`] or two zeros, the number of own sizes, and room for [`MAX_OWN_SIZES`] of
/// them as width, height and millihertz. The room behind the last one is zero.
///
/// The monitor is the one the shorter requests would create, with the same preferred timing and
/// EDID. The own sizes only join what it lists, see [`crate::own_sizes::listed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddSizesRequest {
    pub add: AddRequest,
    pub other: Option<(u32, u32)>,
    sizes: [OwnSize; MAX_OWN_SIZES],
    count: usize,
}

const NONE: OwnSize = OwnSize {
    width: 0,
    height: 0,
    refresh_mhz: 0,
};

impl AddSizesRequest {
    pub const SIZE: usize = AddPairRequest::SIZE + 4 + MAX_OWN_SIZES * 12;

    /// The first [`MAX_OWN_SIZES`] valid ones of `own`.
    #[must_use]
    pub fn new(add: AddRequest, other: Option<(u32, u32)>, own: &[OwnSize]) -> Self {
        let mut sizes = [NONE; MAX_OWN_SIZES];
        let mut count = 0;
        for size in own.iter().filter(|s| s.valid()).take(MAX_OWN_SIZES) {
            sizes[count] = *size;
            count += 1;
        }
        Self {
            add,
            other,
            sizes,
            count,
        }
    }

    #[must_use]
    pub fn sizes(&self) -> &[OwnSize] {
        &self.sizes[..self.count]
    }

    #[must_use]
    pub fn encode(&self) -> [u8; Self::SIZE] {
        let (other_width, other_height) = self.other.unwrap_or_default();
        let mut out = Writer::new()
            .bytes(&self.add.encode())
            .u32(other_width)
            .u32(other_height)
            .u32(self.count as u32);
        for size in &self.sizes {
            out = out.u32(size.width).u32(size.height).u32(size.refresh_mhz);
        }
        out.finish()
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::new(bytes, Self::SIZE)?;
        let add = AddRequest::decode(&r.take::<{ AddRequest::SIZE }>())?;
        let other = Some((r.u32(), r.u32())).filter(|size| *size != (0, 0));
        let count = r.u32() as usize;
        let sizes = core::array::from_fn(|_| OwnSize {
            width: r.u32(),
            height: r.u32(),
            refresh_mhz: r.u32(),
        });
        let request = Self {
            add,
            other,
            sizes,
            count,
        };
        request.validate()?;
        Ok(request)
    }

    pub fn validate(&self) -> Result<(), WireError> {
        self.add.validate()?;
        if let Some((other_width, other_height)) = self.other {
            AddPairRequest {
                add: self.add,
                other_width,
                other_height,
            }
            .validate()?;
        }
        if self.count > MAX_OWN_SIZES
            || !self.sizes[..self.count].iter().all(OwnSize::valid)
            || self.sizes[self.count..].iter().any(|size| *size != NONE)
        {
            return Err(WireError::Invalid("own sizes"));
        }
        Ok(())
    }
}
