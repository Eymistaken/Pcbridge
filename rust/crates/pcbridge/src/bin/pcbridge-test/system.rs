//! What this computer is, and what NixOS needs.

use std::path::PathBuf;

use pcbridge::distro::{self, Family};
use pcbridge::nixos::{self, Outcome};
use pcbridge::platform::{self, Platform};
use pcbridge::{desktop::session, install, native};
use serde_json::{Value as Json, json};

use crate::core::one;
use crate::{Answer, Asked, Objects, give, take};

fn shown(platform: &Platform) -> Answer {
    let mut value = give(platform)?;
    value["desktop_supported"] = platform.desktop_supported().into();
    value["unsupported_reason"] = platform.unsupported_reason().into();
    value["found_line"] = platform.found_line().into();
    value["x11"] = platform.is_x11().into();
    Ok(value)
}

pub fn call(_: &Objects, name: &str, args: &mut Option<Json>) -> Option<Answer> {
    const MODULES: [&str; 4] = ["distro", "platform", "nixos", "install"];
    name.split_once('.')
        .filter(|(module, _)| MODULES.contains(module))?;
    Some(answer(name, args.take()?))
}

fn answer(name: &str, args: Json) -> Answer {
    match name {
        "distro.facts" => {
            let families = [Family::Debian, Family::Arch, Family::Fedora, Family::Nixos];
            let names = |need: &str| families.map(|family| distro::packages(&[need], family));
            let packages: Vec<_> = distro::needs().map(|need| (need, names(need))).collect();
            give(packages)
        }
        "distro.release" => give(distro::parse_release(&one(args)?)),
        "distro.detect" => give(distro::detect(&distro::parse_release(&one(args)?))),
        "distro.family" => give(distro::family()),
        "distro.package_manager" => {
            let (family,): (Family,) = take(args)?;
            give(family.package_manager())
        }
        "distro.packages" => {
            let (needs, family): (Vec<String>, Family) = take(args)?;
            give(distro::packages(
                &needs.iter().map(String::as_str).collect::<Vec<_>>(),
                family,
            ))
        }
        "distro.tesseract_package" => {
            let (language, family): (String, Family) = take(args)?;
            give(distro::tesseract_package(&language, family))
        }
        "distro.tesseract_language" => give(distro::tesseract_language(&one(args)?)),
        "distro.install_argv" => {
            let (names, family): (Vec<String>, Family) = take(args)?;
            give(distro::install_argv(&names, family))
        }
        "distro.install_command" => {
            let (needs, raw, family): (Vec<String>, Vec<String>, Family) = take(args)?;
            let needs: Vec<&str> = needs.iter().map(String::as_str).collect();
            give(distro::install_command(&needs, &raw, family))
        }
        "platform.detect" => {
            let (vars, release): (Option<session::Vars>, Option<String>) = take(args)?;
            let vars = vars.unwrap_or_else(session::environment);
            shown(&platform::detect(&vars, release.as_deref()))
        }
        "platform.graphical_session" => {
            let (vars,): (Option<session::Vars>,) = take(args)?;
            give(platform::graphical_session(
                &vars.unwrap_or_else(session::environment),
            ))
        }
        "platform.desktop_name" => give(platform::desktop_name(&one(args)?)),
        "platform.desktop_version" => give(platform::desktop_version(&one(args)?)),
        "platform.locale_language" => give(platform::locale_language(&one(args)?)),
        "platform.glibc" => give(native::glibc_have()),
        "nixos.facts" => Ok(json!({
            "snippet": nixos::SNIPPET,
            "merge_note": nixos::MERGE_NOTE,
        })),
        "nixos.profile" => give(nixos::profile()),
        "nixos.nix_file" => give(nixos::nix_file()),
        "nixos.profile_argv" => {
            let (file, languages): (PathBuf, String) = take(args)?;
            give(nixos::profile_argv(&file, &languages))
        }
        "nixos.installed_languages" => give(nixos::installed_languages()),
        "nixos.languages" => {
            let (more,): (Vec<String>,) = take(args)?;
            give(nixos::languages(&more))
        }
        "nixos.install_argv" => {
            let (names,): (Vec<String>,) = take(args)?;
            give(nixos::install_argv(&names))
        }
        "nixos.system_packages_hint" => {
            let (names,): (Vec<String>,) = take(args)?;
            give(nixos::system_packages_hint(&names))
        }
        "nixos.with_uinput" => give(nixos::with_uinput(&one(args)?)?),
        "nixos.built_from" => give(nixos::built_from()?),
        "nixos.planned_uinput" => give(nixos::planned_uinput()?),
        "nixos.uinput_state" => give(nixos::uinput_state()),
        "nixos.uinput_hint" => give(nixos::uinput_hint()),
        "nixos.add_uinput" => {
            let (save, sudo, keep): (Asked, Asked, Asked) = take(args)?;
            give(nixos::add_uinput(
                &mut |path| Ok(save.ask(json!([path]))),
                &mut |argv| sudo.ask(json!([argv])),
                &mut |outcome| keep.ask(json!([outcome == Outcome::Changed])),
            ))
        }
        "install.kind" => give(install::kind()),
        "install.prefix" => give(install::prefix()),
        "install.helper_remedy" => {
            let (kind, has_cargo): (install::Kind, bool) = take(args)?;
            give(install::helper_remedy(kind, has_cargo))
        }
        _ => Err(format!("nothing answers to {name}")),
    }
}
