use spacetimedb::{table, ReducerContext, Table};

#[table(accessor = game_go_model)]
pub struct GoModel {
    #[primary_key]
    pub entry: u32,
    pub scale: f32,
    pub radius: f32,
    pub blob: Vec<u8>,
}

/// Each batch with rows rebuilds every gameobject collider.
pub(crate) fn load_models(
    ctx: &ReducerContext,
    mode: crate::world_rows::LoadMode,
    bytes: &[u8],
) -> Result<(), String> {
    use crate::world_rows::LoadMode;
    let rows: Vec<GoModel> =
        crate::world_rows::decode_rows(bytes).map_err(|e| format!("`game_go_model`: {e}"))?;
    for row in &rows {
        check(row).map_err(|e| format!("`game_go_model` row {}: {e}", row.entry))?;
    }
    let models = ctx.db.game_go_model();
    match mode {
        LoadMode::Clear if rows.is_empty() => {
            return Err("`game_go_model`: the import names no model".to_string())
        }
        LoadMode::Clear => {
            let entries: Vec<u32> = models.iter().map(|m| m.entry).collect();
            for entry in entries {
                models.entry().delete(entry);
            }
        }
        LoadMode::Insert if rows.is_empty() => return Ok(()),
        LoadMode::Insert => {}
        LoadMode::Scoped(_) => return Err("`game_go_model` takes no scoped load".to_string()),
    }
    for row in rows {
        let entry = row.entry;
        models
            .try_insert(row)
            .map_err(|e| format!("`game_go_model` row {entry}: {e}"))?;
    }
    crate::go_collider::rebuild_go_colliders(ctx)
}

fn check(model: &GoModel) -> Result<(), String> {
    let tris = lyracore_shared::vmap::decode(&model.blob)
        .map_err(|err| format!("invalid go_model blob: {err:?}"))?;
    if !model.scale.is_finite()
        || model.scale <= 0.0
        || !model.radius.is_finite()
        || model.radius < 0.0
        || tris
            .iter()
            .flat_map(|t| t.verts)
            .flatten()
            .any(|v| !v.is_finite())
    {
        return Err(
            "go_model needs finite geometry, a positive scale and a nonnegative radius".to_string(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(scale: f32, radius: f32, blob: Vec<u8>) -> GoModel {
        GoModel {
            entry: 1,
            scale,
            radius,
            blob,
        }
    }

    #[test]
    fn a_well_formed_model_passes() {
        assert!(check(&model(1.5, 2.25, lyracore_shared::vmap::encode(&[]))).is_ok());
    }

    #[test]
    fn an_invalid_blob_is_refused() {
        assert!(check(&model(1.0, 1.0, vec![0xff; 3])).is_err());
    }

    #[test]
    fn a_malformed_transform_is_refused() {
        let blob = lyracore_shared::vmap::encode(&[]);
        for (scale, radius) in [
            (0.0, 1.0),
            (-1.0, 1.0),
            (f32::NAN, 1.0),
            (1.0, f32::NAN),
            (1.0, -1.0),
        ] {
            assert!(check(&model(scale, radius, blob.clone())).is_err());
        }
    }
}
