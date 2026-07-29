use happyboard::config;
use happyboard::dispatch::Dispatcher;
use happyboard::engine::InternalHandler;
use happyboard::hook::KeyCombo;
use happyboard::logger;
use happyboard::platform;
use happyboard::profile::{ActiveRules, ProfileManager};
use happyboard::window::WindowInfo;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

struct Args {
    config_path: Option<String>,
    help: bool,
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Args, String> {
    let mut parsed = Args {
        config_path: None,
        help: false,
    };
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--h" | "-help" | "--help" => parsed.help = true,
            "-config" | "--config" => match iter.next() {
                Some(value) => parsed.config_path = Some(value),
                None => return Err("flag needs an argument: -config".to_string()),
            },
            _ => {
                if let Some(value) = arg
                    .strip_prefix("-config=")
                    .or_else(|| arg.strip_prefix("--config="))
                {
                    parsed.config_path = Some(value.to_string());
                } else {
                    return Err(format!("flag provided but not defined: {arg}"));
                }
            }
        }
    }
    Ok(parsed)
}

fn usage() -> String {
    "Usage of happyboard:\n  -config string\n    \tpath to config file\n".to_string()
}

fn extract_combos(ar: &ActiveRules) -> Vec<KeyCombo> {
    let mut combos = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for action in &ar.profile.actions {
        let key = format!("{:?}+{}", action.trigger.modifiers, action.trigger.key);
        if seen.insert(key) {
            combos.push(action.trigger.clone());
        }
    }
    combos
}

fn internal_handler() -> InternalHandler {
    Arc::new(|command: &str| {
        log::info!("action engine: internal action (no handler wired): {command}");
    })
}

fn run() -> Result<(), (String, ExitCode)> {
    let args = parse_args(std::env::args().skip(1))
        .map_err(|e| (format!("{e}\n{}", usage()), ExitCode::from(2)))?;
    if args.help {
        print!("{}", usage());
        return Ok(());
    }

    let config_path = args
        .config_path
        .map(PathBuf::from)
        .unwrap_or_else(config::default_config_path);

    let mut cfg = config::load(&config_path).map_err(|e| {
        (
            format!("failed to load config from {}: {e}", config_path.display()),
            ExitCode::from(1),
        )
    })?;

    config::validate(&mut cfg)
        .map_err(|e| (format!("config validation failed: {e}"), ExitCode::from(1)))?;

    let level = logger::parse_level(&cfg.log_level).unwrap_or(logger::Level::Info);
    logger::init(level);

    log::info!(
        "happyboard starting (platform={}, config={}, hijack_enabled={})",
        std::env::consts::OS,
        config_path.display(),
        cfg.hijack_enabled
    );

    let components = platform::create_components(&cfg).map_err(|e| {
        (
            format!("failed to create platform components: {e}"),
            ExitCode::from(1),
        )
    })?;

    let mut profiles = ProfileManager::new(cfg.profiles.clone(), Arc::clone(&components.injector))
        .with_internal_handler(internal_handler());
    profiles.init();
    let profiles = Arc::new(profiles);

    let dispatcher = Arc::new(Dispatcher::new(
        Arc::clone(&components.hook),
        Arc::clone(&profiles),
    ));
    dispatcher.init(cfg.hijack_enabled, &cfg.toggle_key);

    let mut current_combos: Vec<KeyCombo> = Vec::new();
    if let Some(active) = profiles.active() {
        current_combos.extend(extract_combos(&active));
    }
    if let Some(default_rules) = profiles.default() {
        let is_same = profiles
            .active()
            .map(|a| a.profile.name == default_rules.profile.name)
            .unwrap_or(false);
        if !is_same {
            current_combos.extend(extract_combos(&default_rules));
        }
    }

    if dispatcher.is_enabled() && !current_combos.is_empty() {
        if let Err(e) = components.hook.update_grabs(&current_combos) {
            log::error!("failed to set initial grabs: {e}");
        }
    }

    if let Err(e) = components.hook.set_toggle_grab(&cfg.toggle_key) {
        log::warn!("failed to set toggle grab: {e}");
    }

    {
        let hook = Arc::clone(&components.hook);
        let dispatcher_for_cb = Arc::clone(&dispatcher);
        profiles.on_changed(Arc::new(move |current, default_ar| {
            log::info!("profile switched to: {}", current.profile.name);
            let mut combos = extract_combos(current);
            if let Some(default_rules) = default_ar {
                if default_rules.profile.name != current.profile.name {
                    combos.extend(extract_combos(default_rules));
                }
            }
            if dispatcher_for_cb.is_enabled() {
                if let Err(e) = hook.update_grabs(&combos) {
                    log::error!("failed to update grabs on profile switch: {e}");
                }
            }
        }));
    }

    {
        let dispatcher = Arc::clone(&dispatcher);
        components
            .hook
            .set_handler(Arc::new(move |ev| dispatcher.handle_event(&ev)));
    }

    {
        let profiles = Arc::clone(&profiles);
        components
            .monitor
            .start(Arc::new(move |win: WindowInfo| {
                log::debug!(
                    "window focus changed: app_id={} title={}",
                    win.app_id,
                    win.title
                );
                profiles.on_window_focus(win);
            }))
            .map_err(|e| {
                (
                    format!("failed to start window monitor: {e}"),
                    ExitCode::from(1),
                )
            })?;
    }

    if let Err(e) = components.hook.start() {
        let _ = components.monitor.stop();
        return Err((
            format!("failed to start keyboard hook: {e}"),
            ExitCode::from(1),
        ));
    }

    log::info!("happyboard is running. Press Ctrl+C to exit.");

    let mut signals = signal_hook::iterator::Signals::new([
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
    ])
    .map_err(|e| {
        (
            format!("failed to install signal handler: {e}"),
            ExitCode::from(1),
        )
    })?;
    if let Some(_signal) = signals.forever().next() {
        log::info!("shutting down...");
    }

    let _ = components.hook.stop();
    let _ = components.injector.close();
    let _ = components.monitor.stop();
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err((message, code)) => {
            eprintln!("{message}");
            code
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use happyboard::config::{ActionRule, ActionType, Profile};
    use happyboard::keydef;

    #[test]
    fn parse_args_accepts_single_and_double_dash() {
        let a = parse_args(["-config".to_string(), "x.yaml".to_string()]).unwrap();
        assert_eq!(a.config_path.as_deref(), Some("x.yaml"));
        let b = parse_args(["--config".to_string(), "y.yaml".to_string()]).unwrap();
        assert_eq!(b.config_path.as_deref(), Some("y.yaml"));
        let c = parse_args(["-config=z.yaml".to_string()]).unwrap();
        assert_eq!(c.config_path.as_deref(), Some("z.yaml"));
        let d = parse_args(["--config=w.yaml".to_string()]).unwrap();
        assert_eq!(d.config_path.as_deref(), Some("w.yaml"));
        assert_eq!(parse_args(Vec::<String>::new()).unwrap().config_path, None);
    }

    #[test]
    fn parse_args_handles_help_and_errors() {
        assert!(parse_args(["-h".to_string()]).unwrap().help);
        assert!(parse_args(["--help".to_string()]).unwrap().help);
        assert!(parse_args(["-config".to_string()]).is_err());
        assert!(parse_args(["-bogus".to_string()]).is_err());
    }

    #[test]
    fn extract_combos_dedups_trigger_combos() {
        let trigger = KeyCombo::parse("ctrl+shift+r").unwrap();
        let profile = Profile {
            name: "default".to_string(),
            is_default: true,
            actions: vec![
                ActionRule {
                    trigger: trigger.clone(),
                    action_type: Some(ActionType::Shell),
                    command: "true".to_string(),
                    ..Default::default()
                },
                ActionRule {
                    trigger: trigger.clone(),
                    action_type: Some(ActionType::Shell),
                    command: "true".to_string(),
                    ..Default::default()
                },
                ActionRule {
                    trigger: KeyCombo::parse("f1").unwrap(),
                    action_type: Some(ActionType::Shell),
                    command: "true".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let rules = ActiveRules {
            profile,
            actions: happyboard::engine::ActionEngine::new(&[], Arc::new(NoopInjector)),
        };
        let combos = extract_combos(&rules);
        assert_eq!(combos.len(), 2);
        assert_eq!(keydef::combo_key(&combos[0]), "ctrl+shift+r");
        assert_eq!(keydef::combo_key(&combos[1]), "f1");
    }

    struct NoopInjector;
    impl happyboard::inject::KeyInjector for NoopInjector {
        fn tap_key(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn type_text(&self, _: &str, _: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn close(&self) -> anyhow::Result<()> {
            Ok(())
        }
    }
}
