/// `startSoundPlayed` and `midLoadSoundPlayed` (fields of the shared `CrossbowItem` in
/// Vanilla; kept per user here).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UseFlags {
    pub start: bool,
    pub mid: bool,
}
