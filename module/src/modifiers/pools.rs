pub(crate) struct Pool {
    flat: f32,
    multiplier: f32,
}

impl Pool {
    pub(crate) fn new() -> Self {
        Self {
            flat: 0.0,
            multiplier: 1.0,
        }
    }

    pub(crate) fn maximum(&self, base: u32, stat_bonus: f32) -> u32 {
        ((base as f32 + (self.flat + stat_bonus)) * self.multiplier) as u32
    }
}

// Aura::HandleAuraModIncrease{Health,Energy} writes TOTAL_VALUE. The corresponding
// percent handlers multiply TOTAL_PCT, after the stamina or intellect adjustment.
pub(crate) fn pool_modifiers(
    power: u8,
    auras: impl Iterator<Item = crate::modifiers::AuraAmount>,
) -> (Pool, Pool) {
    let mut hp = Pool::new();
    let mut mp = Pool::new();
    for aura in auras.filter(|a| a.kind == lyracore_shared::spell::taxonomy::A_MOD_HEALTH_POWER) {
        let amount = aura.total() as f32;
        match aura.p1 {
            34 => hp.flat += amount,
            133 => hp.multiplier *= (100.0 + amount) / 100.0,
            35 if aura.parameter == i32::from(power) => mp.flat += amount,
            132 if aura.parameter == i32::from(power) => mp.multiplier *= (100.0 + amount) / 100.0,
            _ => {}
        }
    }
    (hp, mp)
}
