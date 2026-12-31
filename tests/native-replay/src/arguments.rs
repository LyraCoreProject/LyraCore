//! The world sockets pass arguments that only the rules check. Before the first good call of each reducer,
//! wrong arguments must fail and change nothing. The rest of the case then runs on the same writer.
use super::*;
use crate::host::{FunctionArgs, native::WorldReducer};
use enum_map::Enum;

#[derive(Default)]
pub struct Refused(BTreeSet<&'static str>);

impl Refused {
    pub fn finish(&self) -> Result<()> {
        ensure!(
            self.0.len() == WorldReducer::LENGTH,
            "wrong arguments only for {:?}",
            self.0
        );
        println!("Refused wrong arguments of {:?}", self.0);
        Ok(())
    }

    pub fn check(
        &mut self,
        pair: &mut Pair,
        name: &str,
        connection: u128,
        good: &[u8],
    ) -> Result<()> {
        let mut reducers = (0..WorldReducer::LENGTH).map(WorldReducer::from_usize);
        let Some(reducer) = reducers.find(|reducer| reducer.name() == name) else {
            return Ok(());
        };
        if !self.0.insert(reducer.name()) {
            return Ok(());
        }
        ensure!(
            valid(&pair.def, name, good),
            "the case has wrong arguments for {name}"
        );
        let mut wrong: Vec<_> = (0..good.len())
            .step_by(1 + good.len() / 64)
            .map(|n| good[..n].to_vec())
            .collect();
        wrong.push([good, &[0]].concat());
        // A fixed seed, so that a failure repeats.
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        for length in 1..=64 {
            let random = std::iter::repeat_with(|| {
                state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
                (state >> 56) as u8
            });
            wrong.push(random.take(length).collect());
        }
        wrong.retain(|args| !valid(&pair.def, name, args));
        for args in wrong {
            let shown = format!("{name} with {args:02x?}");
            pair.native
                .refuse(reducer, cases::OPERATOR, connection, args)
                .context(shown)?;
        }
        compare::tables(
            &pair.def,
            "wrong arguments",
            &pair.rows,
            &pair.native.snapshot()?,
        )
        .context(name.to_string())
    }
}

/// Whether these are the bytes of arguments that a client may send.
fn valid(def: &ModuleDef, name: &str, args: &[u8]) -> bool {
    let bytes = FunctionArgs::Bsatn(args.to_vec().into());
    let decoded = bytes.into_tuple_for_def(def, def.reducer(name).unwrap());
    decoded.is_ok_and(|decoded| bsatn::to_vec(&decoded.tuple).unwrap() == args)
}
