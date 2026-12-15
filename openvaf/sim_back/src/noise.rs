use lasso::Spur;
use mir::Value;

use crate::dae::SimUnknown;

#[derive(Debug, Clone)]
pub enum NoiseSourceKind {
    WhiteNoise {
        pwr: Value,
    },
    FlickerNoise {
        pwr: Value,
        exp: Value,
    },
    /// `noise_table`, and `noise_table_log` if `log` (Verilog-AMS 2023, 4.6.4.3 and
    /// 4.6.4.4). The instance keeps the pairs for the call `site`
    /// (`hir_lower::CallBackKind::TableLocate`), those of a file if `file`. `ready` is 1
    /// where the call was reached with pairs that are a table, and the source has no
    /// noise otherwise.
    NoiseTable {
        log: bool,
        site: u32,
        file: bool,
        ready: Value,
    },
}

#[derive(Debug)]
pub struct NoiseSource {
    pub name: Spur,
    pub kind: NoiseSourceKind,
    pub hi: SimUnknown,
    pub lo: Option<SimUnknown>,
    pub factor: Value,
}

impl NoiseSource {
    pub fn map_vals(&mut self, mut f: impl FnMut(Value) -> Value) {
        self.factor = f(self.factor);
        match &mut self.kind {
            NoiseSourceKind::WhiteNoise { pwr } => *pwr = f(*pwr),
            NoiseSourceKind::FlickerNoise { pwr, exp } => {
                *pwr = f(*pwr);
                *exp = f(*exp);
            }
            NoiseSourceKind::NoiseTable { ready, .. } => *ready = f(*ready),
        }
    }
}
