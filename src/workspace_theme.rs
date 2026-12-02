//! Workspace color values from MonoCode. See docs/licenses/monocode.txt.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceTheme {
    #[default]
    Default,
    Harbor,
    Moss,
    Ember,
    Orchid,
    Tidepool,
    Dune,
    Rosewood,
    Glacier,
    Arcade,
    Ink,
}

#[derive(Clone, Copy)]
pub struct WorkspaceColors {
    pub surface: u32,
    pub panel: u32,
    pub solid: u32,
    pub text: u32,
    pub accent: u32,
    pub link: u32,
}

impl WorkspaceTheme {
    pub const ALL: [Self; 11] = [
        Self::Default,
        Self::Harbor,
        Self::Moss,
        Self::Ember,
        Self::Orchid,
        Self::Tidepool,
        Self::Dune,
        Self::Rosewood,
        Self::Glacier,
        Self::Arcade,
        Self::Ink,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Harbor => "Harbor",
            Self::Moss => "Moss",
            Self::Ember => "Ember",
            Self::Orchid => "Orchid",
            Self::Tidepool => "Tidepool",
            Self::Dune => "Dune",
            Self::Rosewood => "Rosewood",
            Self::Glacier => "Glacier",
            Self::Arcade => "Arcade",
            Self::Ink => "Ink",
        }
    }

    pub fn colors(self, dark: bool) -> WorkspaceColors {
        let [surface, panel, solid, text, accent, link] = match (self, dark) {
            (Self::Default, true) => [0x0d0d0d, 0x060606, 0x141414, 0xebebeb, 0x4da3f5, 0x7dd3fc],
            (Self::Default, false) => [0xf5f5f5, 0xffffff, 0xffffff, 0x2e2e2e, 0x4da3f5, 0x0866c6],
            (Self::Harbor, true) => [0x0b1018, 0x060a10, 0x121a26, 0xdbe4f0, 0x5b9cf2, 0x8cc4ff],
            (Self::Harbor, false) => [0xeef2f7, 0xffffff, 0xffffff, 0x1b2533, 0x2f6fd0, 0x1f5fbf],
            (Self::Moss, true) => [0x0d110e, 0x070a08, 0x151b17, 0xdde5dc, 0x6fbf73, 0x9ad6a0],
            (Self::Moss, false) => [0xf1f4ee, 0xffffff, 0xffffff, 0x1f2a20, 0x3d8a45, 0x2e7a3a],
            (Self::Ember, true) => [0x120e0c, 0x0a0706, 0x1c1613, 0xecdfd6, 0xf08a4b, 0xf6b07c],
            (Self::Ember, false) => [0xf7f2ee, 0xffffff, 0xffffff, 0x2d211b, 0xc75c1e, 0xb4501a],
            (Self::Orchid, true) => [0x110d16, 0x09070c, 0x1a1522, 0xe6def0, 0xb57cf0, 0xcfa6ff],
            (Self::Orchid, false) => [0xf4f0f8, 0xffffff, 0xffffff, 0x261e33, 0x8048c8, 0x6f3bb8],
            (Self::Tidepool, true) => [0x0a1213, 0x050a0b, 0x111c1e, 0xd8e8e8, 0x3fc1b5, 0x7fdcd3],
            (Self::Tidepool, false) => [0xedf5f5, 0xffffff, 0xffffff, 0x162a2b, 0x138a80, 0x0f7a71],
            (Self::Dune, true) => [0x13110d, 0x0b0a07, 0x1d1a14, 0xebe3d2, 0xd9b25c, 0xe8cc8a],
            (Self::Dune, false) => [0xf6f1e7, 0xfffdf8, 0xfffdf8, 0x2e2819, 0xa57d1e, 0x8c6914],
            (Self::Rosewood, true) => [0x140e10, 0x0b0809, 0x1e1518, 0xefdfe3, 0xe7798f, 0xf2a6b4],
            (Self::Rosewood, false) => [0xf8f0f2, 0xffffff, 0xffffff, 0x2f1f24, 0xc0405c, 0xa8344f],
            (Self::Glacier, true) => [0x0e1114, 0x080a0c, 0x161a1e, 0xe1e7ec, 0x7fb4d9, 0xa7d0ec],
            (Self::Glacier, false) => [0xf2f5f8, 0xffffff, 0xffffff, 0x20262d, 0x3a7aa8, 0x2d6a96],
            (Self::Arcade, true) => [0x0f0b1a, 0x08060f, 0x181229, 0xece6ff, 0xff5fd2, 0x5ff2ff],
            (Self::Arcade, false) => [0xf5f2fc, 0xffffff, 0xffffff, 0x231a3a, 0xc2189a, 0x0a7f90],
            (Self::Ink, true) => [0x000000, 0x000000, 0x0a0a0a, 0xf5f5f5, 0x7aa7ff, 0x9cc0ff],
            (Self::Ink, false) => [0xffffff, 0xffffff, 0xffffff, 0x000000, 0x0050d8, 0x0040b0],
        };
        WorkspaceColors {
            surface,
            panel,
            solid,
            text,
            accent,
            link,
        }
    }
}
