//! Pool lookups, vocabulary accessors and step implementation hashes.

use super::*;
use anyhow::{anyhow, bail, Result};
use mlua::Value as LuaValue;
use serde_json::Value;

use crate::keys::{impl_hash, sha256, Hash32, Key};
use crate::lua::Vm;
use crate::provider::Provider;
use crate::steps::{Hook, StepId};
use std::path::Path;

impl Pool {
    /// The functions attached at a point, in the order they run.
    pub fn chain(&self, step: StepId, hook: Hook) -> Vec<Rc<Function>> {
        self.chains
            .get(&Point { step, hook })
            .map_or_else(Vec::new, |slots| {
                slots.iter().map(|s| s.function.clone()).collect()
            })
    }

    /// The VM a function runs on: the one its origin shares.
    pub fn vm(&self, function: &Function) -> &Vm {
        &self.vms[function.origin]
    }

    pub fn function(&self, id: &str) -> Option<&Rc<Function>> {
        self.functions.iter().find(|f| f.id == id)
    }

    pub fn functions(&self) -> &[Rc<Function>] {
        &self.functions
    }

    pub fn origins(&self) -> &[Origin] {
        &self.origins
    }

    /// The program of a script step: the one the last origin ships.
    pub fn program(&self, step: StepId) -> Option<&Rc<Function>> {
        self.programs.get(&step)
    }

    /// Whether a crawler manifest allows private addresses.
    pub fn allow_private(&self) -> bool {
        self.allow_private
    }

    pub fn provider(&self) -> Option<&Provider> {
        self.provider.as_ref()
    }

    pub fn engine(&self) -> Option<&crate::engine::Engine> {
        self.engine.as_ref()
    }

    pub fn engine_key(&self) -> Option<Key> {
        self.engine_key
    }

    /// The adapter vocabulary's data, as JSON without functions.
    pub fn vocab(&self) -> &Value {
        &self.vocab
    }

    /// The anonymous profiles the adapter declares.
    pub fn profiles(&self) -> &[String] {
        &self.profiles
    }

    /// The bound packs' sound pools.
    pub fn sounds(&self) -> &crate::sounds::SoundPools {
        &self.sounds
    }

    /// The pool key: every entry, in id order.
    pub fn sound_key(&self) -> Key {
        self.sounds.key()
    }

    /// What `ctx.vocab` holds in a call: the adapter vocabulary, with the
    /// cues' tag lists from the sound pools under `cue`.
    pub fn vocab_for_call(&self) -> Value {
        let mut base = match &self.vocab {
            Value::Object(map) => map.clone(),
            _ => serde_json::Map::new(),
        };
        base.insert("cue".to_owned(), self.sounds.cue_vocab());
        Value::Object(base)
    }

    /// The adapter's normalization of text, or the text itself when absent.
    pub fn normalize(&self, text: &str) -> Result<String> {
        let Some((rank, function)) = &self.normalize else {
            return Ok(text.to_owned());
        };
        let vm = &self.vms[*rank];
        let input = vm.to_lua(&Value::String(text.to_owned()))?;
        match vm.call(function, vec![input])? {
            Some(LuaValue::String(back)) => back
                .to_str()
                .map(|s| s.to_owned())
                .map_err(|e| anyhow!("{e}")),
            Some(_) => bail!("the adapter vocabulary's normalize did not return a string"),
            None => bail!("the adapter vocabulary's normalize returned nothing"),
        }
    }

    /// The key of the adapter vocabulary, when one is bound.
    pub fn vocab_key(&self) -> Option<Key> {
        self.vocab_key
    }

    /// The folder the origins live under. Core is always the first origin,
    /// at its root.
    pub fn origins_root(&self) -> &Path {
        self.origins[0]
            .dir
            .parent()
            .expect("an origin's folder has a parent")
    }

    /// `impl(step)` (spec §9): the step's version and every function attached
    /// to it, by code and by parameters.
    pub fn implementation(&self, step: StepId, version: u32) -> Hash32 {
        let mut parts = Vec::new();
        if let Some(function) = self.program(step) {
            parts.push(function.code);
            parts.push(sha256(
                &serde_json::to_vec(&function.params).unwrap_or_default(),
            ));
        }
        for hook in HOOKS {
            for function in self.chain(step, hook) {
                parts.push(function.code);
                parts.push(sha256(
                    &serde_json::to_vec(&function.params).unwrap_or_default(),
                ));
            }
        }
        impl_hash(step, version, &parts)
    }
}
