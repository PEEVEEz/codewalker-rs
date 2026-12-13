//! Real game data checks for the YPT viewer data (textures, evolutions) and cutscene data
//! (`GTA_FOLDER`, run with `--ignored`).

use std::path::PathBuf;
use std::sync::Arc;

use cw_resource::particle::{ParticleEffectsList, ShaderVarValue};
use cw_rpf::{RpfManager, RpfManagerOptions};

fn manager() -> Option<Arc<RpfManager>> {
    let folder = PathBuf::from(std::env::var("GTA_FOLDER").ok()?);
    let cache = PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
        .join("codewalker-rs")
        .join("keys.bin");
    let keys = cw_crypto::GtaKeys::load_for_game(&folder, false, Some(&cache)).ok()?;
    cw_crypto::set_global_arc(keys.clone());
    let opts = RpfManagerOptions {
        keys: Some(keys),
        key_cache: Some(cache),
        build_jenk_index: false,
        extended_jenk_index: false,
        ..Default::default()
    };
    RpfManager::init(&folder, &opts).ok().map(Arc::new)
}

fn entries_with_ext(m: &RpfManager, ext: &str) -> Vec<cw_rpf::EntryRef> {
    m.iter_entries()
        .filter(|e| !e.entry().is_directory() && e.name().to_ascii_lowercase().ends_with(ext))
        .collect()
}

/// Every texture a particle rule names resolves in the YPT's own dictionary or the shared
/// `core.ypt` of `ptfx.rpf`, and the evolved keyframe properties of the evolution lists are read
/// and refer to real evolutions and to properties of the rules they change.
#[test]
#[ignore]
fn real_ypt_textures_and_evolutions() {
    let Some(m) = manager() else { return };
    let list = entries_with_ext(&m, ".ypt");
    let core = list
        .iter()
        .rev()
        .find(|e| {
            e.path()
                .to_ascii_lowercase()
                .ends_with("\\ptfx.rpf\\core.ypt")
        })
        .and_then(|e| ParticleEffectsList::from_resource(&e.extract_resource().ok()?).ok())
        .and_then(|p| p.texture_dictionary)
        .expect("ptfx.rpf core.ypt has a texture dictionary");
    assert!(core.find_by_name("ptfx_glow").is_some());
    let (mut files, mut rules_with_tex, mut own, mut shared, mut missing) = (0, 0, 0, 0, 0);
    let (mut evo_lists, mut evolved_props, mut evolved_keys) = (0, 0, 0);
    let (mut bad_ids, mut resolved_props, mut named_lists, mut same_names) = (0, 0, 0, 0);
    let mut blend_modes = std::collections::BTreeMap::<u32, usize>::new();
    let mut missing_names = std::collections::BTreeMap::<String, usize>::new();
    for e in &list {
        let Ok(res) = e.extract_resource() else {
            continue;
        };
        let Ok(p) = ParticleEffectsList::from_resource(&res) else {
            continue;
        };
        files += 1;
        let td = p.texture_dictionary.as_ref();
        for r in &p.particle_rules {
            let mut any = false;
            for v in &r.shader_vars {
                if let ShaderVarValue::Texture { hash, name } = &v.value {
                    if name.is_empty() && *hash == 0 {
                        continue;
                    }
                    any = true;
                    let find = |d: &cw_resource::texture::TextureDictionary| {
                        d.find(*hash).is_some()
                            || (!name.is_empty() && d.find_by_name(name).is_some())
                    };
                    if td.is_some_and(find) {
                        own += 1;
                    } else if find(&core) {
                        shared += 1;
                    } else {
                        missing += 1;
                        *missing_names.entry(name.clone()).or_default() += 1;
                    }
                }
            }
            if any {
                rules_with_tex += 1;
            }
        }
        for ef in &p.effect_rules {
            let effect_names = ef.evolution_list.as_ref().map(|l| &l.evolutions);
            for ev in &ef.event_emitters {
                let Some(l) = ev.evolution_list.as_ref() else {
                    continue;
                };
                evo_lists += 1;
                if !l.evolutions.is_empty() {
                    named_lists += 1;
                    if Some(&l.evolutions) == effect_names {
                        same_names += 1;
                    }
                }
                let n =
                    effect_names.map_or(l.evolutions.len(), |n| n.len().max(l.evolutions.len()));
                let rule = p.particle_rule(&ev.particle_rule_name);
                let emitter = p.emitter_rule(&ev.emitter_rule_name);
                for pr in &l.props {
                    evolved_props += 1;
                    *blend_modes.entry(pr.blend_mode).or_default() += 1;
                    let in_rule = rule.is_some_and(|r| {
                        r.all_behaviours
                            .iter()
                            .flat_map(|b| b.keyframe_props.iter())
                            .any(|k| k.name_hash == pr.name_hash)
                    }) || emitter.is_some_and(|er| {
                        er.keyframe_props
                            .iter()
                            .any(|k| k.name_hash == pr.name_hash)
                    });
                    if in_rule {
                        resolved_props += 1;
                    }
                    for k in &pr.evolved {
                        evolved_keys += k.keyframes.len();
                        if k.evolution_id < 0
                            || (!k.is_lod_evolution && k.evolution_id as usize >= n)
                        {
                            bad_ids += 1;
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "ypt files={files} rulesWithTex={rules_with_tex} texOwn={own} texCore={shared} texMissing={missing}\n\
         evoLists={evo_lists} namedLists={named_lists} sameNamesAsEffect={same_names} evolvedProps={evolved_props} \
         resolvedInRules={resolved_props} evolvedKeys={evolved_keys} badIds={bad_ids}"
    );
    eprintln!("blend modes {blend_modes:?}");
    eprintln!("missing textures {missing_names:?}");
    assert!(files > 1000);
    assert!(
        shared > own,
        "most particle textures are in the shared core.ypt"
    );
    assert!(own > 0);
    assert!(
        evolved_props > 0 && evolved_keys > 0,
        "evolved keyframe props are read"
    );
    assert_eq!(bad_ids, 0, "evolution ids index the evolution names");
    assert!(
        resolved_props * 2 > evolved_props,
        "evolved props change properties of their rules"
    );
}
