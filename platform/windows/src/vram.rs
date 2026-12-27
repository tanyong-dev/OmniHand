//! Sum the dedicated usage counter over physical adapters, not process allocations.
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::Performance::*;

pub struct Vram {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}
impl Drop for Vram {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}
impl Vram {
    pub fn open() -> Option<Self> {
        let mut query = null_mut();
        let name: Vec<u16> = r"\GPU Adapter Memory(*)\Dedicated Usage"
            .encode_utf16()
            .chain([0])
            .collect();
        unsafe {
            if PdhOpenQueryW(null(), 0, &mut query) != 0 {
                return None;
            }
            let mut pdh = Self {
                query,
                counter: null_mut(),
            };
            if PdhAddEnglishCounterW(query, name.as_ptr(), 0, &mut pdh.counter) != 0 {
                return None;
            }
            PdhCollectQueryData(query);
            Some(pdh)
        }
    }
    pub fn usage(&mut self) -> Option<u64> {
        let (mut bytes, mut count) = (0, 0);
        unsafe {
            if PdhCollectQueryData(self.query) != 0
                || PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_LARGE,
                    &mut bytes,
                    &mut count,
                    null_mut(),
                ) != PDH_MORE_DATA
                || !(1..=1048576).contains(&bytes)
            {
                return None;
            }
            // PDH writes an array followed by the corresponding instance strings.
            let mut data = vec![
                PDH_FMT_COUNTERVALUE_ITEM_W::default();
                (bytes as usize).div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>())
            ];
            if PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_LARGE,
                &mut bytes,
                &mut count,
                data.as_mut_ptr(),
            ) != 0
                || count == 0
            {
                return None;
            }
            data.get(..count as usize)?
                .iter()
                .try_fold(0u64, |total, item| {
                    let value = item.FmtValue;
                    if value.CStatus > 1 {
                        return None;
                    }
                    total.checked_add(u64::try_from(value.Anonymous.largeValue).ok()?)
                })
        }
    }
}
