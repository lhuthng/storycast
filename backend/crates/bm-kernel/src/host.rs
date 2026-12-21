//! The host calls: what a function may reach outside Lua. `html.select`,
//! `url_join` and `chapter_id` are there for every function; `ctx.http` and
//! `ctx.store` only for one that declares them (spec §7, §18).

mod html;
pub(crate) mod net;

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Table, Value as LuaValue};

use crate::functions::Function;
use crate::ids::ChapterId;
use crate::keys::Hash32;
use crate::lua::{Fault, Vm};
use crate::store::{BlobKind, Store};

#[allow(unused_imports)]
pub(crate) use net::{delay, hurry, Net};

/// Puts `html`, `url_join` and `chapter_id` in a VM's globals.
pub(crate) fn globals(vm: &Vm) -> Result<(), Fault> {
    let table = vm.table()?;
    let mark = vm.object_mark();
    let clock = vm.clock();
    let select = vm.lua().create_function(
        move |lua: &mlua::Lua, (document, selector): (String, String)| {
            // Parsing is the host's work, not the function's, so the call's clock waits.
            let _stopped = clock.stop();
            let found = html::select(&document, &selector).map_err(mlua::Error::RuntimeError)?;
            let list = lua.create_table()?;
            for (at, one) in found.iter().enumerate() {
                let row = lua.create_table()?;
                row.set("text", one.text.as_str())?;
                let attrs = lua.create_table()?;
                for (name, value) in &one.attrs {
                    attrs.set(name.as_str(), value.as_str())?;
                }
                attrs.set_metatable(Some(mark.clone()))?;
                row.set("attrs", attrs)?;
                row.set("html", one.html.as_str())?;
                list.set(at + 1, row)?;
            }
            Ok(list)
        },
    )?;
    table.set("select", select)?;
    let id = vm
        .lua()
        .create_function(|_: &mlua::Lua, (url,): (String,)| {
            Ok(ChapterId::from_url(&url).to_string())
        })?;
    let join = vm
        .lua()
        .create_function(|_: &mlua::Lua, (base, link): (String, String)| {
            reqwest::Url::parse(&base)
                .and_then(|base| base.join(&link))
                .map(|url| url.to_string())
                .map_err(|e| {
                    mlua::Error::RuntimeError(format!("{link:?} beside {base:?} is not a URL: {e}"))
                })
        })?;
    vm.global("html", LuaValue::Table(table))?;
    vm.global("url_join", LuaValue::Function(join))?;
    vm.global("chapter_id", LuaValue::Function(id))?;
    Ok(())
}

/// Puts the host calls a function declared on its `ctx`. The ones it did not
/// declare are there too, and say what to add when used.
pub(crate) fn on_ctx(
    vm: &Vm,
    ctx: &Table,
    function: &Function,
    state: Rc<RefCell<Net>>,
    store: Store,
) -> Result<(), Fault> {
    let http = if function.http {
        http(vm, state)?
    } else {
        sealed(vm, &function.id, "http")?
    };
    let store = if function.store {
        crate::host::store(vm, store)?
    } else {
        sealed(vm, &function.id, "store")?
    };
    ctx.set("http", http)?;
    ctx.set("store", store)?;
    Ok(())
}

/// `ctx.http`, for a function that declared it.
fn http(vm: &Vm, state: Rc<RefCell<Net>>) -> Result<Table, Fault> {
    let table = vm.table()?;
    let clock = vm.clock();
    let get = vm
        .lua()
        .create_function(move |lua: &mlua::Lua, (url,): (String,)| {
            // The request keeps its own timeouts, so the call's clock waits.
            let _stopped = clock.stop();
            let mut state = state.borrow_mut();
            let (page, text) = state
                .get(&url)
                .map_err(|failure| mlua::Error::RuntimeError(format!("{failure}")))?;
            let table = lua.create_table()?;
            table.set("url", page.url.as_str())?;
            table.set("status", page.status)?;
            let headers = lua.create_table()?;
            for (at, (name, value)) in page.headers.iter().enumerate() {
                headers.set(
                    at + 1,
                    lua.create_sequence_from([name.as_str(), value.as_str()])?,
                )?;
            }
            table.set("headers", headers)?;
            let body = lua.create_table()?;
            body.set("kind", page.body.kind.dir())?;
            body.set("hash", page.body.hash.to_string())?;
            body.set("size", page.body.size)?;
            table.set("body", body)?;
            table.set("text", text.as_str())?;
            Ok(table)
        })?;
    table.set("get", get)?;
    Ok(table)
}

/// `ctx.store`, for a function that declared it: a text blob read back.
fn store(vm: &Vm, store: Store) -> Result<Table, Fault> {
    let table = vm.table()?;
    let get = vm
        .lua()
        .create_function(move |_: &mlua::Lua, (hash,): (String,)| {
            let hash: Hash32 = hash.parse().map_err(|_| {
                mlua::Error::RuntimeError(format!("{hash:?} is not a hash, which is 64 hex digits"))
            })?;
            let bytes = store
                .get(BlobKind::Text, &hash)
                .map_err(|e| mlua::Error::RuntimeError(format!("{e:#}")))?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        })?;
    table.set("get", get)?;
    Ok(table)
}

/// The table an undeclared host call is: any use names what the module must declare.
fn sealed(vm: &Vm, id: &str, name: &'static str) -> Result<Table, Fault> {
    let table = vm.table()?;
    let id = id.to_owned();
    let meta = vm.table()?;
    meta.set(
        "__index",
        vm.lua().create_function(
            move |_: &mlua::Lua,
                  (_table, key): (mlua::Value, String)|
                  -> mlua::Result<mlua::Value> {
                Err(mlua::Error::RuntimeError(format!(
                    "{id}: ctx.{name}.{key} needs `{name} = true` in the module"
                )))
            },
        )?,
    )?;
    table.set_metatable(Some(meta))?;
    Ok(table)
}

#[cfg(test)]
mod tests;
