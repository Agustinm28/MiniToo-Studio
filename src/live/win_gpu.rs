//! Load, temperature and memory of the graphics card on Windows, whatever its make: the sources
//! Task Manager uses (performance counters, DXGI, the display driver interface).

use std::collections::HashMap;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows_sys::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid,
    D3DKMTQueryAdapterInfo, KMTQAITYPE_ADAPTERPERFDATA,
};
use windows_sys::Win32::Foundation::LUID;
use windows_sys::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
    PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};

pub struct Gpu {
    query: PDH_HQUERY,
    load: PDH_HCOUNTER,
    memory: PDH_HCOUNTER,
    luid: LUID,
    /// how the counters name this card
    tag: String,
    total: f64,
}

// SAFETY: PDH handles may be used from any thread, one at a time (`read` takes `&mut self`)
unsafe impl Send for Gpu {}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: our own query, closed once
        unsafe { PdhCloseQuery(self.query) };
    }
}

impl Gpu {
    /// The card with the most memory of its own.
    pub fn open() -> Option<Gpu> {
        let mut best: Option<(usize, LUID)> = None;
        // SAFETY: plain COM calls
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            for i in 0.. {
                let Ok(adapter) = factory.EnumAdapters1(i) else { break };
                let Ok(d) = adapter.GetDesc1() else { continue };
                if d.DedicatedVideoMemory > best.map_or(0, |b| b.0) {
                    best = Some((d.DedicatedVideoMemory, LUID { LowPart: d.AdapterLuid.LowPart, HighPart: d.AdapterLuid.HighPart }));
                }
            }
        }
        let (total, luid) = best?;
        let tag = format!("luid_0x{:08x}_0x{:08x}_", luid.HighPart, luid.LowPart);
        let mut gpu = Gpu { query: std::ptr::null_mut(), load: std::ptr::null_mut(), memory: std::ptr::null_mut(), luid, tag, total: total as f64 };
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        // SAFETY: null-terminated paths, out pointers to live fields
        let ok = unsafe {
            PdhOpenQueryW(std::ptr::null(), 0, &mut gpu.query) == 0
                && PdhAddEnglishCounterW(gpu.query, wide(r"\GPU Engine(*)\Utilization Percentage").as_ptr(), 0, &mut gpu.load) == 0
                && PdhAddEnglishCounterW(gpu.query, wide(r"\GPU Adapter Memory(*)\Dedicated Usage").as_ptr(), 0, &mut gpu.memory) == 0
        };
        ok.then_some(gpu)
    }

    /// (load %, temperature, memory used and total in bytes). No load on the first call: it is
    /// measured between two calls.
    pub fn read(&mut self) -> (Option<f64>, Option<f64>, Option<(f64, f64)>) {
        // SAFETY: a valid query
        unsafe { PdhCollectQueryData(self.query) };
        let used: Vec<f64> = values(self.memory).into_iter().filter(|(n, _)| n.contains(&self.tag)).map(|(_, v)| v).collect();
        (busiest_engine(&values(self.load), &self.tag), self.temperature(), (!used.is_empty()).then(|| (used.iter().sum(), self.total)))
    }

    fn temperature(&self) -> Option<f64> {
        let mut data = D3DKMT_ADAPTER_PERFDATA::default();
        // SAFETY: the structures match the query type, the adapter is closed after use
        unsafe {
            let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: self.luid, hAdapter: 0 };
            if D3DKMTOpenAdapterFromLuid(&mut open) != 0 {
                return None;
            }
            let mut q = D3DKMT_QUERYADAPTERINFO {
                hAdapter: open.hAdapter,
                Type: KMTQAITYPE_ADAPTERPERFDATA,
                pPrivateDriverData: (&raw mut data).cast(),
                PrivateDriverDataSize: size_of::<D3DKMT_ADAPTER_PERFDATA>() as u32,
            };
            let status = D3DKMTQueryAdapterInfo(&mut q);
            D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: open.hAdapter });
            // tenths of a degree; 0 when the driver does not tell
            (status == 0 && data.Temperature > 0).then(|| data.Temperature as f64 / 10.0)
        }
    }
}

/// The load of a card is that of its busiest engine; an engine's is the sum over processes.
/// Instances look like `pid_4_luid_0x00000000_0x0000c0de_phys_0_eng_0_engtype_3d`.
fn busiest_engine(values: &[(String, f64)], tag: &str) -> Option<f64> {
    let mut engines: HashMap<&str, f64> = HashMap::new();
    for (name, v) in values {
        if let Some(at) = name.find(tag) {
            *engines.entry(&name[at..]).or_default() += v;
        }
    }
    engines.into_values().reduce(f64::max).map(|v| v.min(100.0))
}

/// Every instance of a counter, names in lower case.
fn values(counter: PDH_HCOUNTER) -> Vec<(String, f64)> {
    let (mut size, mut count) = (0u32, 0u32);
    // SAFETY: the buffer has the size PDH asked for and the alignment of its items; the names
    // point into it
    unsafe {
        if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut()) != PDH_MORE_DATA {
            return Vec::new();
        }
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, items) != 0 {
            return Vec::new();
        }
        std::slice::from_raw_parts(items, count as usize)
            .iter()
            .filter(|i| i.FmtValue.CStatus <= 1) // valid data, new data
            .map(|i| {
                let len = (0..).take_while(|&n| *i.szName.add(n) != 0).count();
                (String::from_utf16_lossy(std::slice::from_raw_parts(i.szName, len)).to_lowercase(), i.FmtValue.Anonymous.doubleValue)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_is_the_busiest_engine() {
        let v = |n: &str, x: f64| (n.to_string(), x);
        let all = [
            v("pid_1_luid_0x0_0xa_phys_0_eng_0_engtype_3d", 30.0),
            v("pid_2_luid_0x0_0xa_phys_0_eng_0_engtype_3d", 25.0),
            v("pid_1_luid_0x0_0xa_phys_0_eng_1_engtype_copy", 40.0),
            v("pid_1_luid_0x0_0xb_phys_0_eng_0_engtype_3d", 90.0),
        ];
        assert_eq!(busiest_engine(&all, "luid_0x0_0xa_"), Some(55.0));
        assert_eq!(busiest_engine(&all, "luid_0x0_0xc_"), None);
    }
}
