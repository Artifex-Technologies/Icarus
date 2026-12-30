//! A vehicle's module data read once, for the window and `icarus mcp`: the set chosen as `icarus obd data` chooses it
//! (`choose`: the one remembered for this vehicle, else the only one that fits its make, model year and model; never a
//! guess), each module's values read through moddata's gates (services 21 and 22 only, paced, airbag modules identity
//! only), and what each request did kept in the vehicle's state, as the command line keeps it. Read-only.

use crate::doubt::Facts;
use crate::link::Link;
use crate::lowbattery::Watch;
use crate::moddata::{
    self, Loaded, Outcome, Pacer, Place, Scope, State, VariantAsk, VariantChoice,
};
use crate::vehicles::{self, Profile};
use crate::{garage, j1979, report};

/// How the message starts when no set fits: the window then offers to get one.
pub const NO_SET: &str = "no module-data set fits this vehicle";

/// The set for this vehicle: `wanted` (`--set`), else the one its state names, else the only one that fits. Nothing is
/// guessed: with the make, model year or model unknown, a set that names one does not fit (it is named with --set), and
/// the simulated vehicle's set is refused on any other vehicle however it is named.
pub fn choose<'a>(
    sets: &'a [Loaded],
    wanted: Option<&str>,
    state: &State,
    make: Option<&str>,
    year: Option<u16>,
    model: Option<&str>,
    vin: Option<&str>,
) -> Result<&'a Loaded, String> {
    if let Some(n) = wanted.or(state.set.as_deref()) {
        if let Some(why) = moddata::set_refused(n, vin) {
            return Err(why);
        }
        return sets
            .iter()
            .find(|s| s.set.name == n)
            .ok_or_else(|| format!("no module-data set named {n:?} (icarus data lists them)"));
    }
    let fit = moddata::sets_for(sets, make, year, model, vin);
    match fit.as_slice() {
        [one] => Ok(one),
        [] => {
            let mut unknown = Vec::new();
            if make.is_none() {
                unknown.push("make (--make NAME)");
            }
            if year.is_none() {
                unknown.push("model year (--year YYYY)");
            }
            if model.is_none() {
                unknown.push("model (name the vehicle: icarus garage VIN \"2017 Toyota Tacoma\")");
            }
            Err(format!(
                "{NO_SET} ({} {}{}){}: get one with icarus data get MAKE MODEL (from \
                 github.com/OBDb), import a file with icarus import obdb FILE.json, or name one with --set",
                year.map(|y| y.to_string()).unwrap_or_default(),
                make.unwrap_or("unknown make"),
                model.map(|m| format!(" {m}")).unwrap_or_default(),
                if unknown.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; its {} is not known, and a set is never guessed",
                        unknown.join(", ")
                    )
                }
            ))
        }
        many => Err(format!(
            "several sets fit ({}): choose one with --set NAME (it is remembered for this vehicle)",
            many.iter()
                .map(|s| s.set.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The chosen set as used on this vehicle (`Loaded::on_vehicle`: the gates decided by the vehicle's make too), with a note
/// when the set is for another make or the vehicle's make is not known.
pub fn on_vehicle(set: &Loaded, all: &[Profile], make: Option<&str>) -> (Loaded, Option<String>) {
    let note = match make {
        Some(m) if !m.eq_ignore_ascii_case(&set.set.make) => Some(format!(
            "the set {:?} is for {:?}, this vehicle is {m:?}: the stricter of the two makes' airbag gates holds",
            set.set.name, set.set.make
        )),
        None if !set.set.make.is_empty() => Some(format!(
            "this vehicle's make is not known: a module of unknown kind in the set {:?} gets no data request, since it \
             could be the airbag module",
            set.set.name
        )),
        _ => None,
    };
    (set.on_vehicle(all, make), note)
}

/// What a recording says at its start of the modules it does not record because none of their files is picked
/// (ICA-184: `Chosen::asks`), each with where to choose one.
pub fn unrecorded(asks: &[VariantAsk]) -> Vec<String> {
    asks.iter()
        .map(|a| {
            format!(
                "not recorded: {}; choose one on the Modules page, or with icarus obd data --variant {}=FILE",
                a.words(),
                a.label
            )
        })
        .collect()
}

/// A value that read as a number.
#[derive(Clone, Debug, PartialEq)]
pub struct NumberRead {
    pub name: String,
    /// In the definition's own unit.
    pub value: f64,
    pub unit: String,
    /// Not known to be right on this vehicle: its set marks it unverified (as it does a guess named by hand), and I have not
    /// marked it checked.
    pub unverified: bool,
    /// It cannot be right on this vehicle (`doubt`).
    pub doubted: bool,
}

/// One module's values as read.
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleValues {
    /// "701", "750.2A".
    pub label: String,
    pub name: String,
    /// (value name, its reading with its unit, checked on this vehicle).
    pub values: Vec<(String, String, bool)>,
    /// The values that read as a number, for what needs the number rather than its text (an odometer offered for the
    /// maintenance log, the health check's misfire counts).
    pub numbers: Vec<NumberRead>,
    /// What else happened: a request refused or unanswered, the module not reachable yet.
    pub notes: Vec<String>,
}

/// What one reading of the vehicle's module data gave.
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleValues {
    pub set: String,
    /// The set's source and its attribution, shown wherever its values are.
    pub attribution: String,
    pub notes: Vec<String>,
    pub modules: Vec<ModuleValues>,
    /// Modules with several files in the set none of which their identity or an earlier choice picked (ICA-184): none
    /// of them was read, and I choose one (`choose_variant`).
    pub asks: Vec<VariantAsk>,
}

impl VehicleValues {
    /// As text (icarus mcp, plain reports).
    pub fn text(&self) -> String {
        let mut o = format!("Module data from the set {}.\n", self.set);
        for n in &self.notes {
            o += &format!("Note: {n}\n");
        }
        for a in &self.asks {
            o += &format!("Not read: {}\n", a.words());
        }
        for m in &self.modules {
            o += &format!("\n{}  {}\n", m.label, m.name);
            for (name, v, checked) in &m.values {
                o += &format!(
                    "  {name}: {v}{}\n",
                    if *checked {
                        " (checked on this vehicle)"
                    } else {
                        ""
                    }
                );
            }
            for n in &m.notes {
                o += &format!("  {n}\n");
            }
        }
        if !self.attribution.is_empty() {
            o += &format!("\n{}\n", self.attribution);
        }
        o
    }
}

/// The set chosen for the vehicle on `link`, as `read` and a drive recording use it: the VIN read, its model year, make
/// and model (the garage), the vehicle's state (what it refused before), and the set as `choose` picks it, gated for the
/// vehicle (`on_vehicle`).
pub struct Chosen {
    pub set: Loaded,
    pub scope: Scope,
    pub state: State,
    pub state_path: Option<std::path::PathBuf>,
    /// The state names another set than the one chosen now (it is to be kept).
    pub new_set: bool,
    pub notes: Vec<String>,
    /// The modules with several files in the set (variants) none of which was picked (`Loaded::pick_variants`).
    pub asks: Vec<VariantAsk>,
    /// The VIN as read.
    pub vin: Option<String>,
}

/// Chooses the vehicle's module-data set (`Chosen`): one VIN read, the user's sets and the vehicle's state read, and of
/// each module with several files in the set the one its identity, or my choice, picks (ICA-184).
pub fn choose_for(link: &mut dyn Link, profiles: &[Profile]) -> Result<Chosen, String> {
    choose_for_with(link, profiles, &[])
}

/// `choose_for`, with choices of variant files made for this run (`run`: the window's for its connection, `obd data
/// --variant`'s), which come before what the module's identity and the state's kept choices pick (`Loaded::pick_with`).
pub fn choose_for_with(
    link: &mut dyn Link,
    profiles: &[Profile],
    run: &[VariantChoice],
) -> Result<Chosen, String> {
    let mut c = chosen_set(link, profiles)?;
    let picked = c.set.pick_variants(link, &c.state, run);
    c.notes.extend(picked.notes);
    c.asks = picked.asks;
    Ok(c)
}

/// The set and the vehicle's state, before any variant is picked.
fn chosen_set(link: &mut dyn Link, profiles: &[Profile]) -> Result<Chosen, String> {
    let vin_s = j1979::vin(link).map_err(|e| e.to_string())?;
    let vin = vin_s.as_deref();
    let year = garage::model_year(vin);
    let make = vin
        .and_then(|v| vehicles::for_vin(profiles, v))
        .map(|p| p.id.clone());
    let model = garage::model(vin);
    let state_path = moddata::state_path(vin)?;
    let mut state = match &state_path {
        Some(p) => State::load(p)?,
        None => State::default(),
    };
    let mut notes = Vec::new();
    if crate::guest::on() {
        notes.push(format!(
            "{}: what each request did is kept for this reading only",
            crate::guest::SAID
        ));
    } else if state_path.is_none() {
        notes.push(
            "the VIN could not be read, so what each request did is kept for this reading only"
                .to_string(),
        );
    }
    let (mut sets, problems) = moddata::load_all(moddata::user_dir().as_deref(), profiles);
    notes.extend(crate::obdb_get::add_stored(
        &mut sets,
        crate::obdb_get::dir().as_deref(),
        profiles,
        make.as_deref(),
        year,
        model.as_deref(),
        vin,
    ));
    notes.extend(
        problems
            .into_iter()
            .map(|p| format!("a set was left out: {p}")),
    );
    let chosen = choose(
        &sets,
        None,
        &state,
        make.as_deref(),
        year,
        model.as_deref(),
        vin,
    )?;
    let (set, note) = on_vehicle(chosen, profiles, make.as_deref());
    notes.extend(note);
    let new_set = state.set.as_deref() != Some(set.set.name.as_str());
    state.set = Some(set.set.name.clone());
    let scope = Scope {
        year,
        all_years: false,
        refused_before: state.refused_keys(),
        retry: false,
        silent: crate::silent::Silent::beside(state_path.as_deref()),
    };
    Ok(Chosen {
        set,
        scope,
        state,
        state_path,
        new_set,
        notes,
        asks: Vec::new(),
        vin: vin_s,
    })
}

/// Keeps `file` as the module-data file of the module at `at` on the vehicle on `link` (ICA-184), in its state
/// (`State::choose_variant`): true when kept, false where the vehicle's state keeps nothing (a guest session, a
/// stand-in, a VIN that could not be read), when the choice holds for the run only (`choose_for_with`). The file must
/// be one of that module's files in the vehicle's set. Nothing is sent to the module.
pub fn choose_variant(
    link: &mut dyn Link,
    profiles: &[Profile],
    at: Place,
    file: &str,
) -> Result<bool, String> {
    let Chosen {
        set,
        mut state,
        state_path,
        ..
    } = chosen_set(link, profiles)?;
    let files: Vec<&str> = set
        .variants
        .iter()
        .filter(|m| moddata::place(m) == at)
        .map(|m| m.file.as_str())
        .collect();
    if !files.contains(&file) {
        return Err(if files.is_empty() {
            format!(
                "the set {} has one file for that module, not several",
                set.set.name
            )
        } else {
            format!(
                "{file} is not one of that module's files ({})",
                files.join(", ")
            )
        });
    }
    // a stand-in (the simulated vehicle, a replayed capture) keeps no choice, nor does a guest's or an unread VIN's
    let Some(path) = state_path.filter(|_| link.stand_in().is_none()) else {
        return Ok(false);
    };
    // chosen where the identity matched none of the files or several (the Modules page asks only then)
    state.choose_variant(at, file, &report::now()[..10], false);
    state.save(&path)?;
    Ok(true)
}

/// Reads the vehicle's module data once: every module of the chosen set with data requests, or only the one whose label
/// or request ID is `module` ("701", "750.2A"). Values in US units when `us`.
pub fn read(
    link: &mut dyn Link,
    profiles: &[Profile],
    module: Option<&str>,
    us: bool,
) -> Result<VehicleValues, String> {
    read_with(link, profiles, module, None, &[], us, Watch::off())
}

/// `read`, with choices of variant files made for this run (`choose_for_with`), stopped when the battery falls too low
/// (ICA-306): what was read until then is given, with a note.
pub fn read_choosing(
    link: &mut dyn Link,
    profiles: &[Profile],
    run: &[VariantChoice],
    us: bool,
    battery: Watch,
) -> Result<VehicleValues, String> {
    read_with(link, profiles, None, None, run, us, battery)
}

/// `read`, of only the values `only` takes (the health check's misfire counts, ICA-214): a request none of whose values
/// it takes is not sent, and a module with none is not asked.
pub fn read_values(
    link: &mut dyn Link,
    profiles: &[Profile],
    only: &dyn Fn(&icarus_core::moddata::ValueDef) -> bool,
    us: bool,
) -> Result<VehicleValues, String> {
    read_with(link, profiles, None, Some(only), &[], us, Watch::off())
}

fn read_with(
    link: &mut dyn Link,
    profiles: &[Profile],
    module: Option<&str>,
    only: Option<&dyn Fn(&icarus_core::moddata::ValueDef) -> bool>,
    run: &[VariantChoice],
    us: bool,
    battery: Watch,
) -> Result<VehicleValues, String> {
    let Chosen {
        set,
        scope,
        mut state,
        state_path,
        new_set,
        mut notes,
        asks,
        vin,
    } = choose_for_with(link, profiles, run)?;
    let today = report::now()[..10].to_string();
    let wanted = |m: &icarus_core::moddata::ModuleDef| match module {
        None => {
            !m.requests.is_empty()
                && only.is_none_or(|f| m.requests.iter().any(|r| r.values.iter().any(f)))
        }
        Some(want) => {
            m.module.label().eq_ignore_ascii_case(want)
                || u32::from_str_radix(want.trim_start_matches("0x"), 16).ok() == Some(m.module.tx)
        }
    };
    let mut pacer = Pacer::real(link.stand_in().is_some()).with_battery(battery);
    // a few values picked out (the health check's counts) are not held against anything: no request is added
    let facts = match only {
        None => Facts::read(link, vin.as_deref()),
        Some(_) => Facts::default(),
    };
    let mut changed = new_set;
    let mut modules = Vec::new();
    for m in set.modules.iter().filter(|m| wanted(m)) {
        if let Some(why) = pacer.battery_stops(link) {
            notes.push(why);
            break;
        }
        let mut mv = ModuleValues {
            label: m.module.label(),
            name: m.module.name.clone(),
            values: Vec::new(),
            numbers: Vec::new(),
            notes: Vec::new(),
        };
        if let Err(why) = moddata::reachable(m) {
            mv.notes.push(why.to_string());
            modules.push(mv);
            continue;
        }
        if let Some(why) = set
            .gates
            .identity_only(&m.module)
            .filter(|_| m.requests.is_empty())
        {
            mv.notes.push(why);
        }
        for (r, mut o) in moddata::read_module(link, &mut pacer, &set.gates, m, &scope, only) {
            changed |= state.record(moddata::key(m, r), &o, &today);
            facts.mark(r, &mut o);
            match o {
                Outcome::Values(vs) => {
                    for mut v in vs {
                        let checked = state.checked(moddata::place(m), r, &v.id).is_some();
                        // my own check on the vehicle comes before what it is held against
                        v.doubt = v.doubt.filter(|_| !checked);
                        mv.values.push((v.name.clone(), v.text(us), checked));
                        if let icarus_core::moddata::Shown::Number(x) = v.shown {
                            mv.numbers.push(NumberRead {
                                name: v.name.clone(),
                                value: x,
                                unit: v.unit.clone(),
                                unverified: v.unverified && !checked,
                                doubted: v.doubt.is_some(),
                            });
                        }
                    }
                }
                Outcome::NotDue => {}
                other => mv
                    .notes
                    .push(format!("{}: {}", r.label(), other.describe())),
            }
        }
        modules.push(mv);
    }
    if module.is_some() && modules.is_empty() {
        return Err(format!(
            "the set {} has no module {}",
            set.set.name,
            module.unwrap_or("")
        ));
    }
    if changed {
        if let Some(p) = &state_path {
            state.save(p)?;
        }
    }
    Ok(VehicleValues {
        set: set.set.name.clone(),
        attribution: set.set.source.attribution.clone(),
        notes,
        modules,
        asks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;

    /// ICA-184 review: a recording says at its start which modules it does not record because none of their files is
    /// picked, each with where to choose one.
    #[test]
    fn a_recording_says_which_modules_it_does_not_record() {
        let ask = VariantAsk {
            place: (0x700, None),
            label: "700".into(),
            name: "engine (UDS)".into(),
            files: vec![
                ("700.toml".into(), "part A".into()),
                ("700_708.toml".into(), String::new()),
            ],
            why: "its identity matches none of them".into(),
        };
        assert_eq!(
            unrecorded(&[ask]),
            ["not recorded: 700 engine (UDS): several files for this module (700.toml: part A; 700_708.toml) and its \
              identity matches none of them: none is read until one is chosen; choose one on the Modules page, or with \
              icarus obd data --variant 700=FILE"]
        );
        assert!(unrecorded(&[]).is_empty());
    }

    #[test]
    fn the_simulated_vehicle_reads_its_own_set() {
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let profiles = vehicles::builtin();
        let all = read(&mut elm, &profiles, None, false).unwrap();
        assert_eq!(all.set, "sim");
        let labels: Vec<&str> = all.modules.iter().map(|m| m.label.as_str()).collect();
        assert!(
            labels.contains(&"700") && labels.contains(&"701"),
            "{labels:?}"
        );
        assert!(all.modules.iter().any(|m| !m.values.is_empty()), "{all:?}");
        // each value that reads as a number is there as a number too, in its definition's own unit
        assert!(
            all.modules.iter().any(|m| !m.numbers.is_empty()
                && m.numbers
                    .iter()
                    .all(|n| m.values.iter().any(|v| v.0 == n.name))),
            "{all:?}"
        );
        // ICA-277: and whether it is not known to be right on this vehicle, as its text says it (unless I marked it checked)
        let marks: Vec<(bool, bool)> = all
            .modules
            .iter()
            .flat_map(|m| m.numbers.iter().map(move |n| (m, n)))
            .map(|(m, n)| {
                let v = m.values.iter().find(|v| v.0 == n.name).unwrap();
                (n.unverified, v.1.contains("unverified") && !v.2)
            })
            .collect();
        assert!(marks.iter().all(|(mark, said)| mark == said), "{all:?}");
        assert!(
            marks.contains(&(true, true)) && marks.contains(&(false, false)),
            "{marks:?}"
        );
        let one = read(&mut elm, &profiles, Some("701"), false).unwrap();
        assert_eq!(one.modules.len(), 1);
        assert!(one.text().contains("701"));
        assert!(read(&mut elm, &profiles, Some("7FF"), false).is_err());
    }
}
