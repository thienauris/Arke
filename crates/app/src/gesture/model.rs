//! STUB for CI only.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gesture { pub id: String, pub name: String, pub points: Vec<[f32; 2]> }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Command { pub kind: String, pub arg: String }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Action { pub name: String, pub gesture: String, pub commands: Vec<Command> }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppRule { pub name: String, pub exe: String, pub actions: Vec<Action> }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config { pub gestures: Vec<Gesture>, pub apps: Vec<AppRule> }
impl Config { pub fn default_config() -> Self { Self::default() } }
