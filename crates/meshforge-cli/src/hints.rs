//! Fix hints for command API errors, CLI flavour. The hint logic lives in
//! the core (`meshforge::command::hints`, shared with the browser runtime);
//! this file only says how to run a command or raise a limit from the CLI.

use meshforge::command::hints::{self, HintEnv};
use serde_json::Value;

/// Where session objects came from, to write runnable hint commands.
#[derive(Default)]
pub struct HintCtx {
    /// (object name, `--in` spec that loads it).
    pub inputs: Vec<(String, String)>,
    /// The `--session` file, if any.
    pub session: Option<String>,
}

impl HintEnv for HintCtx {
    fn run_with(&self, object: &str, cmd: &str) -> String {
        if let Some(s) = &self.session {
            return format!("Run meshforge apply --session {s} -e '{cmd}'");
        }
        match self.inputs.iter().find(|(o, _)| o == object) {
            Some((_, spec)) => format!("Run 'meshforge apply - --in {spec}' with {cmd} on stdin"),
            None => format!("Add {cmd} to your commands before the failing one"),
        }
    }
    fn ops_ref(&self, op: Option<&str>) -> String {
        match op {
            Some(o) => format!("'meshforge ops {o}'"),
            None => "'meshforge ops --all'".into(),
        }
    }
    fn naming(&self) -> String {
        "Objects are named after the --in file stem (or --in name=path); list them with {\"op\":\"query\"}".into()
    }
    fn empty_session(&self) -> String {
        "the session is empty: load a file with --in NAME=path.glb, or start with {\"op\":\"create_primitive\",\"kind\":\"cube\",\"name\":\"box\"}".into()
    }
    fn raise_limit(&self, limit: u64, total: bool) -> String {
        let (flag, key) = if total {
            ("--max-total-faces", "max_total_faces")
        } else {
            ("--max-faces", "max_faces")
        };
        let more = limit.saturating_mul(2).max(1);
        format!("raise the limit ({limit}) with {flag} N, or {{\"op\":\"set_limits\",\"{key}\":{more}}} before this command")
    }
    fn missing_object(&self) -> Option<String> {
        Some("(Or pass --object NAME to 'meshforge apply' to fill it in for every command.)".into())
    }
    fn import(&self) -> String {
        "check the data is a valid .glb/.gltf (import_gltf) or OBJ text (import_obj), base64-encoded; or load files with --in instead".into()
    }
}

/// A hint for an API error object (`{"code":..,"message":..,...}`), given the
/// command that failed (if known).
pub fn for_api_error(err: &Value, cmd: Option<&Value>, ctx: &HintCtx) -> String {
    hints::for_error(err, cmd, ctx)
}
