//! What the sprite, guard and style tests share: temporary projects, tool calls and test art.

#![allow(dead_code, clippy::unwrap_used)]

use std::path::Path;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_replay::TempDir;
use sb_unity::agents::tools::unity::sprite_generate::{
    GeneratorOptions, SpriteGenerateTool, encode_png,
};

pub const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

/// A project folder with an empty `Assets/`.
pub struct Project {
    pub dir: TempDir,
}

impl Project {
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.join("Assets")).unwrap();
        Project { dir }
    }

    pub fn root(&self) -> String {
        self.dir.path()
    }

    pub fn path(&self, rel: &str) -> String {
        self.dir.join(rel)
    }

    pub fn exists(&self, rel: &str) -> bool {
        Path::new(&self.path(rel)).exists()
    }

    pub fn mkdir(&self, rel: &str) {
        std::fs::create_dir_all(self.path(rel)).unwrap();
    }

    pub fn put(&self, rel: &str, bytes: impl AsRef<[u8]>) {
        std::fs::write(self.path(rel), bytes).unwrap();
    }

    pub fn bytes(&self, rel: &str) -> Vec<u8> {
        std::fs::read(self.path(rel)).unwrap()
    }

    pub fn text(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path(rel)).unwrap()
    }

    pub fn context(&self) -> ToolContext {
        ToolContext {
            project_path: self.root(),
            working_directory: self.root(),
            ..ToolContext::default()
        }
    }
}

/// `new SpriteGenerateTool({ localAvailable: () => false })`: never asks the machine.
pub fn procedural_tool() -> SpriteGenerateTool {
    SpriteGenerateTool::new(GeneratorOptions {
        local_available: Rc::new(|_| false),
        runner: None,
        spec_for: None,
        device: None,
    })
}

/// `tool.execute(input, context)` on a runtime of its own; `input` is JSON.
pub fn execute(
    tool: &SpriteGenerateTool,
    input: &str,
    context: ToolContext,
) -> ToolExecutionResult {
    let input = sb_js::json::parse(input)
        .unwrap()
        .as_object()
        .cloned()
        .unwrap();
    let tool = tool.clone();
    sb_rt::run(async move { tool.execute(input, context).await })
        .unwrap()
        .unwrap()
}

pub fn said(result: &ToolExecutionResult) -> String {
    result.content.to_string_lossy()
}

pub fn is_error(result: &ToolExecutionResult) -> bool {
    result.is_error == Some(true)
}

/// Width and height out of the PNG's IHDR.
pub fn png_size(png: &[u8]) -> (u32, u32) {
    let at = |from: usize| u32::from_be_bytes(png[from..from + 4].try_into().unwrap());
    (at(16), at(20))
}

fn square(size: u32, pixel: impl Fn(u32) -> [u8; 4]) -> Vec<u8> {
    let rgba: Vec<u8> = (0..size * size).flat_map(pixel).collect();
    encode_png(size, size, &rgba).unwrap()
}

/// A sprite no placeholder rule would call flat: every pixel its own colour.
pub fn drawn(size: u32) -> Vec<u8> {
    square(size, |i| {
        [
            (i * 7 % 256) as u8,
            (i * 13 % 256) as u8,
            (i * 29 % 256) as u8,
            255,
        ]
    })
}

#[derive(Clone, Copy)]
pub enum Kind {
    /// One colour everywhere.
    Flat,
    /// Drawn art.
    Noise,
}

/// The guard test's `png(side, side, kind)`.
pub fn art(side: u32, kind: Kind) -> Vec<u8> {
    square(side, |i| {
        let (x, y) = (i % side, i / side);
        let v = match kind {
            Kind::Flat => 40,
            Kind::Noise => (x * 37 + y * 91) % 251,
        };
        [v as u8, (v * 7 % 251) as u8, (v * 13 % 251) as u8, 255]
    })
}
