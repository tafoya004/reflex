pub mod lua_vm;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::action::Action;
use crate::input::keymap::action_from_name;
use crate::ui::modals::ToastKind;
use lua_vm::{LuaTable, LuaVal, LuaVm, NativeDispatch};

/// Read-only snapshot of live `AppState` fields exposed to Lua scripts (`reflex.get_info()`,
/// `reflex.get_text(...)`).
#[derive(Debug, Clone, Default)]
pub struct PluginContextSnapshot {
    pub active_pane: String,
    pub mode: String,
    pub layout: String,
    pub theme: String,
    pub left_title: String,
    pub right_title: String,
    pub base_title: String,
    pub left_text: String,
    pub right_text: String,
    pub base_text: String,
    pub hunks: usize,
    pub added: usize,
    pub removed: usize,
    pub modified: usize,
    pub merge_mode: bool,
    pub conflicts: usize,
}

/// Side effect queued by a Lua script or hook, applied safely by `AppState` after the call returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginEffect {
    Notify { message: String, kind: ToastKind },
    DispatchAction(Action),
    SetOption { key: String, value: String },
    SetPaneText { pane: String, text: String },
}

/// Metadata for a user-defined custom command registered via `reflex.command(...)`.
#[derive(Debug, Clone)]
pub struct CustomLuaCommand {
    pub name: String,
    pub description: String,
    callback: LuaVal,
}

/// Holds the embedded `LuaVm`, registered custom commands, lifecycle hooks (`on_start`,
/// `on_save`, `on_diff`, `on_open`, `on_mode`), and dynamic statusline widgets.
#[derive(Debug)]
pub struct PluginHost {
    vm: LuaVm,
    init_path: PathBuf,
    loaded: bool,
    commands: BTreeMap<String, CustomLuaCommand>,
    hooks: BTreeMap<String, Vec<LuaVal>>,
    statusline_fns: Vec<LuaVal>,
    pub cached_statusline: Vec<String>,
}

struct ExecBridge<'a> {
    snapshot: &'a PluginContextSnapshot,
    commands: &'a mut BTreeMap<String, CustomLuaCommand>,
    hooks: &'a mut BTreeMap<String, Vec<LuaVal>>,
    statusline_fns: &'a mut Vec<LuaVal>,
    effects: Vec<PluginEffect>,
}

impl NativeDispatch for ExecBridge<'_> {
    fn call_native(&mut self, name: &str, args: Vec<LuaVal>) -> Result<LuaVal, String> {
        match name {
            "std.print" => {
                let msg = args
                    .iter()
                    .map(LuaVal::to_lua_string)
                    .collect::<Vec<_>>()
                    .join("\t");
                self.effects.push(PluginEffect::Notify {
                    message: msg,
                    kind: ToastKind::Info,
                });
                Ok(LuaVal::Nil)
            }
            "reflex.notify" => {
                let msg = args
                    .first()
                    .map(LuaVal::to_lua_string)
                    .unwrap_or_default();
                let level = args
                    .get(1)
                    .and_then(LuaVal::as_str)
                    .unwrap_or("info")
                    .to_ascii_lowercase();
                let kind = match level.as_str() {
                    "success" | "ok" => ToastKind::Success,
                    "warn" | "warning" => ToastKind::Warning,
                    "error" | "err" => ToastKind::Error,
                    _ => ToastKind::Info,
                };
                self.effects
                    .push(PluginEffect::Notify { message: msg, kind });
                Ok(LuaVal::Nil)
            }
            "reflex.action" => {
                let Some(act_name) = args.first().and_then(LuaVal::as_str) else {
                    return Err("reflex.action(name) expects a string".to_string());
                };
                let Some(act) = action_from_name(act_name) else {
                    return Err(format!("unknown reflex action: \"{act_name}\""));
                };
                self.effects.push(PluginEffect::DispatchAction(act));
                Ok(LuaVal::Bool(true))
            }
            "reflex.set" => {
                let Some(key) = args.first().and_then(LuaVal::as_str) else {
                    return Err("reflex.set(key, value) expects string key".to_string());
                };
                let val = args
                    .get(1)
                    .map(LuaVal::to_lua_string)
                    .unwrap_or_default();
                self.effects.push(PluginEffect::SetOption {
                    key: key.to_string(),
                    value: val,
                });
                Ok(LuaVal::Nil)
            }
            "reflex.get_text" => {
                let which = args
                    .first()
                    .and_then(LuaVal::as_str)
                    .unwrap_or("active")
                    .to_ascii_lowercase();
                let txt = match which.as_str() {
                    "left" | "a" | "local" => &self.snapshot.left_text,
                    "right" | "b" | "remote" => &self.snapshot.right_text,
                    "base" | "merged" | "center" => &self.snapshot.base_text,
                    _ => match self.snapshot.active_pane.as_str() {
                        "right" => &self.snapshot.right_text,
                        "base" => &self.snapshot.base_text,
                        _ => &self.snapshot.left_text,
                    },
                };
                Ok(LuaVal::Str(txt.clone()))
            }
            "reflex.set_text" => {
                let (pane, text) = if args.len() >= 2 {
                    (
                        args[0].to_lua_string().to_ascii_lowercase(),
                        args[1].to_lua_string(),
                    )
                } else if let Some(first) = args.first() {
                    ("active".to_string(), first.to_lua_string())
                } else {
                    return Err("reflex.set_text([pane,] text) expects text".to_string());
                };
                self.effects.push(PluginEffect::SetPaneText { pane, text });
                Ok(LuaVal::Nil)
            }
            "reflex.get_info" => Ok(snapshot_to_lua_table(self.snapshot)),
            "reflex.command" => {
                // Accepts `reflex.command(name, fn)` or `reflex.command(name, description, fn)`.
                let Some(cmd_name) = args.first().and_then(LuaVal::as_str) else {
                    return Err("reflex.command(name, [desc,] fn) expects command name".to_string());
                };
                let clean_name = cmd_name.trim().trim_start_matches(':').to_ascii_lowercase();
                if clean_name.is_empty() {
                    return Err("reflex.command name cannot be empty".to_string());
                }
                let (desc, cb) = match (args.get(1), args.get(2)) {
                    (Some(LuaVal::Str(d)), Some(f @ LuaVal::Closure(_))) => {
                        (d.clone(), f.clone())
                    }
                    (Some(f @ LuaVal::Closure(_)), _) => {
                        (format!("Lua command :{clean_name}"), f.clone())
                    }
                    _ => {
                        return Err(
                            "reflex.command requires a Lua function callback".to_string()
                        );
                    }
                };
                self.commands.insert(
                    clean_name.clone(),
                    CustomLuaCommand {
                        name: clean_name,
                        description: desc,
                        callback: cb,
                    },
                );
                Ok(LuaVal::Nil)
            }
            "reflex.on" => {
                let Some(event) = args.first().and_then(LuaVal::as_str) else {
                    return Err("reflex.on(event, fn) expects event name".to_string());
                };
                let Some(cb @ LuaVal::Closure(_)) = args.get(1) else {
                    return Err("reflex.on(event, fn) expects function callback".to_string());
                };
                self.hooks
                    .entry(event.trim().to_ascii_lowercase())
                    .or_default()
                    .push(cb.clone());
                Ok(LuaVal::Nil)
            }
            "reflex.statusline" => {
                let Some(cb @ LuaVal::Closure(_)) = args.first() else {
                    return Err("reflex.statusline(fn) expects a function".to_string());
                };
                self.statusline_fns.push(cb.clone());
                Ok(LuaVal::Nil)
            }
            other => Err(format!("unknown native function: {other}")),
        }
    }
}

impl PluginHost {
    pub fn new(config_dir: &Path) -> Self {
        let vm = LuaVm::new();
        install_reflex_api(&vm);
        Self {
            vm,
            init_path: config_dir.join("init.lua"),
            loaded: false,
            commands: BTreeMap::new(),
            hooks: BTreeMap::new(),
            statusline_fns: Vec::new(),
            cached_statusline: Vec::new(),
        }
    }

    pub fn init_path(&self) -> &Path {
        &self.init_path
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub fn has_statusline_widgets(&self) -> bool {
        !self.statusline_fns.is_empty()
    }

    /// Lists registered custom Lua commands `(name, description)` for Command Palette & Help.
    pub fn command_list(&self) -> Vec<(String, String)> {
        self.commands
            .values()
            .map(|c| (c.name.clone(), c.description.clone()))
            .collect()
    }

    pub fn has_command(&self, name: &str) -> bool {
        self.commands
            .contains_key(&name.trim().to_ascii_lowercase())
    }

    /// Loads or hot-reloads `<config_dir>/init.lua` if present.
    pub fn load_init_lua(
        &mut self,
        snapshot: &PluginContextSnapshot,
    ) -> Result<(bool, Vec<PluginEffect>), String> {
        self.vm = LuaVm::new();
        install_reflex_api(&self.vm);
        self.commands.clear();
        self.hooks.clear();
        self.statusline_fns.clear();
        self.cached_statusline.clear();
        self.loaded = false;

        if !self.init_path.is_file() {
            return Ok((false, Vec::new()));
        }

        let source = fs::read_to_string(&self.init_path)
            .map_err(|e| format!("Could not read {}: {e}", self.init_path.display()))?;
        let effects = self.eval_str(&source, snapshot)?;
        self.loaded = true;
        Ok((true, effects))
    }

    /// Evaluates an arbitrary Lua snippet (used by `:lua <code>` and `init.lua`).
    pub fn eval_str(
        &mut self,
        code: &str,
        snapshot: &PluginContextSnapshot,
    ) -> Result<Vec<PluginEffect>, String> {
        let mut bridge = ExecBridge {
            snapshot,
            commands: &mut self.commands,
            hooks: &mut self.hooks,
            statusline_fns: &mut self.statusline_fns,
            effects: Vec::new(),
        };
        self.vm.exec(code, &mut bridge)?;
        Ok(bridge.effects)
    }

    /// Runs a registered custom Lua command (`:<name> [arg]`).
    pub fn run_command(
        &mut self,
        name: &str,
        arg: &str,
        snapshot: &PluginContextSnapshot,
    ) -> Result<Vec<PluginEffect>, String> {
        let key = name.trim().to_ascii_lowercase();
        let cb = self
            .commands
            .get(&key)
            .map(|c| c.callback.clone())
            .ok_or_else(|| format!("Unknown Lua command: :{key}"))?;

        let mut bridge = ExecBridge {
            snapshot,
            commands: &mut self.commands,
            hooks: &mut self.hooks,
            statusline_fns: &mut self.statusline_fns,
            effects: Vec::new(),
        };
        let info = snapshot_to_lua_table(snapshot);
        self.vm
            .call_value(&cb, vec![LuaVal::Str(arg.to_string()), info], &mut bridge)?;
        Ok(bridge.effects)
    }

    /// Triggers all hooks registered for `event` (`on_start`, `on_save`, `on_diff`, `on_open`, `on_mode`).
    pub fn trigger_hook(
        &mut self,
        event: &str,
        ctx_fields: &[(&str, LuaVal)],
        snapshot: &PluginContextSnapshot,
    ) -> (Vec<PluginEffect>, Vec<String>) {
        let key = event.trim().to_ascii_lowercase();
        let callbacks = match self.hooks.get(&key) {
            Some(list) if !list.is_empty() => list.clone(),
            _ => return (Vec::new(), Vec::new()),
        };

        let ctx_tbl = LuaTable::new_rc();
        {
            let mut t = ctx_tbl.borrow_mut();
            for (k, v) in ctx_fields {
                t.set_str(*k, v.clone());
            }
        }
        let ctx_val = LuaVal::Table(ctx_tbl);

        let mut all_effects = Vec::new();
        let mut errors = Vec::new();
        for cb in callbacks {
            let mut bridge = ExecBridge {
                snapshot,
                commands: &mut self.commands,
                hooks: &mut self.hooks,
                statusline_fns: &mut self.statusline_fns,
                effects: Vec::new(),
            };
            match self.vm.call_value(&cb, vec![ctx_val.clone()], &mut bridge) {
                Ok(_) => all_effects.extend(bridge.effects),
                Err(e) => errors.push(format!("init.lua [{key}]: {e}")),
            }
        }
        (all_effects, errors)
    }

    /// Re-evaluates registered `reflex.statusline(fn)` widgets and caches their non-empty outputs.
    pub fn refresh_statusline(&mut self, snapshot: &PluginContextSnapshot) {
        if self.statusline_fns.is_empty() {
            self.cached_statusline.clear();
            return;
        }
        let fns = self.statusline_fns.clone();
        let info = snapshot_to_lua_table(snapshot);
        let mut widgets = Vec::with_capacity(fns.len());
        for cb in fns {
            let mut bridge = ExecBridge {
                snapshot,
                commands: &mut self.commands,
                hooks: &mut self.hooks,
                statusline_fns: &mut self.statusline_fns,
                effects: Vec::new(),
            };
            if let Ok(val) = self.vm.call_value(&cb, vec![info.clone()], &mut bridge)
                && !matches!(val, LuaVal::Nil | LuaVal::Bool(false))
            {
                let text = val.to_lua_string();
                if !text.trim().is_empty() {
                    widgets.push(text);
                }
            }
        }
        self.cached_statusline = widgets;
    }
}

fn install_reflex_api(vm: &LuaVm) {
    let api = LuaTable::new_rc();
    {
        let mut t = api.borrow_mut();
        for name in [
            "notify",
            "action",
            "set",
            "get_text",
            "set_text",
            "get_info",
            "command",
            "on",
            "statusline",
        ] {
            t.set_str(name, LuaVal::Native(format!("reflex.{name}")));
        }
    }
    vm.set_global("reflex", LuaVal::Table(api));
}

fn snapshot_to_lua_table(snap: &PluginContextSnapshot) -> LuaVal {
    let tbl = LuaTable::new_rc();
    {
        let mut t = tbl.borrow_mut();
        t.set_str("active_pane", LuaVal::Str(snap.active_pane.clone()));
        t.set_str("mode", LuaVal::Str(snap.mode.clone()));
        t.set_str("layout", LuaVal::Str(snap.layout.clone()));
        t.set_str("theme", LuaVal::Str(snap.theme.clone()));
        t.set_str("left_title", LuaVal::Str(snap.left_title.clone()));
        t.set_str("right_title", LuaVal::Str(snap.right_title.clone()));
        t.set_str("base_title", LuaVal::Str(snap.base_title.clone()));
        t.set_str("hunks", LuaVal::Number(snap.hunks as f64));
        t.set_str("added", LuaVal::Number(snap.added as f64));
        t.set_str("removed", LuaVal::Number(snap.removed as f64));
        t.set_str("modified", LuaVal::Number(snap.modified as f64));
        t.set_str("merge_mode", LuaVal::Bool(snap.merge_mode));
        t.set_str("conflicts", LuaVal::Number(snap.conflicts as f64));
    }
    LuaVal::Table(tbl)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_init_lua_registers_commands_hooks_and_statusline() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_lua_plugin_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(
            dir.join("init.lua"),
            r#"
            reflex.command("shout", "Uppercase active pane", function(arg)
                local cur = reflex.get_text("active")
                reflex.set_text("active", string.upper(cur) .. arg)
                reflex.notify("Shouted!", "success")
            end)

            reflex.on("on_save", function(ctx)
                reflex.notify("Saved " .. ctx.path, "info")
            end)

            reflex.statusline(function(info)
                return "H:" .. tostring(info.hunks)
            end)
            "#,
        )
        .unwrap();

        let snap = PluginContextSnapshot {
            active_pane: "left".to_string(),
            left_text: "hello".to_string(),
            hunks: 3,
            ..PluginContextSnapshot::default()
        };

        let mut host = PluginHost::new(&dir);
        let (loaded, effects) = host.load_init_lua(&snap).expect("load init.lua");
        assert!(loaded);
        assert!(effects.is_empty());
        assert!(host.has_command("shout"));

        let cmd_effects = host.run_command("shout", "!", &snap).expect("run shout");
        assert_eq!(
            cmd_effects,
            vec![
                PluginEffect::SetPaneText {
                    pane: "active".to_string(),
                    text: "HELLO!".to_string(),
                },
                PluginEffect::Notify {
                    message: "Shouted!".to_string(),
                    kind: ToastKind::Success,
                },
            ]
        );

        let (hook_effects, errs) = host.trigger_hook(
            "on_save",
            &[("path", LuaVal::Str("demo.rs".to_string()))],
            &snap,
        );
        assert!(errs.is_empty());
        assert_eq!(
            hook_effects,
            vec![PluginEffect::Notify {
                message: "Saved demo.rs".to_string(),
                kind: ToastKind::Info,
            }]
        );

        host.refresh_statusline(&snap);
        assert_eq!(host.cached_statusline, vec!["H:3".to_string()]);

        let _ = fs::remove_dir_all(&dir);
    }
}
