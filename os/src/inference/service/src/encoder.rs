// SPDX-License-Identifier: MPL-2.0

//! The service and the host comparison run exactly the same tokenizer,
//! context checks and embedding calculation.

use super::{Placement, Wanted};
use std::sync::Arc;
use store::api::inference::MAX_EMBED_BYTES;
use tokenizer::WordPiece;
use transformer::encoder::Encoder;

/// A single file pins both the vocabulary and the weights. An encoder
/// does not interpret a system turn or maintain a conversation history.
pub fn validate(wanted: &Wanted) -> Result<(), &'static str> {
    store::api::inference::encoder_name(&wanted.name)?;
    if wanted.placement == Some(Placement::Gpu) {
        return Err("encoding requires CPU placement");
    }
    if wanted.parts.len() != 1 || wanted.parts[0].sha256 != wanted.sha256 {
        return Err("an encoder requires one complete GGUF file");
    }
    if wanted.system.is_some() || wanted.conversations != 1 {
        return Err("an encoder accepts one independent request and no system turn");
    }
    Ok(())
}

pub struct EmbeddingModel {
    tokenizer: WordPiece,
    encoder: Encoder,
    context: usize,
}

impl EmbeddingModel {
    pub fn new(
        header: &gguf::Header,
        file: Arc<Vec<u8>>,
        context: Option<u32>,
    ) -> Result<Self, String> {
        let tokenizer = WordPiece::new(header).map_err(|e| e.to_string())?;
        let encoder = Encoder::new(header, file).map_err(|e| e.to_string())?;
        if tokenizer.vocabulary() != encoder.vocabulary() {
            return Err("encoder vocabulary and token embedding table differ".into());
        }
        let context = context.map_or(encoder.context(), |n| n as usize);
        if !(2..=encoder.context()).contains(&context) {
            return Err("encoder context must fit the model and its two special tokens".into());
        }
        Ok(Self {
            tokenizer,
            encoder,
            context,
        })
    }

    pub fn dimension(&self) -> usize {
        self.encoder.dimension()
    }

    pub fn context(&self) -> usize {
        self.context
    }

    pub fn scratch_bytes(&self) -> usize {
        self.encoder.scratch_bytes()
    }

    pub fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        if text.len() > MAX_EMBED_BYTES {
            return Err("embedding text exceeds 64 KiB".into());
        }
        let ids = self.tokenizer.encode(text).map_err(|e| e.to_string())?;
        if ids.len() > self.context {
            return Err("text exceeds the configured encoder context".into());
        }
        self.encoder.embed(&ids).map_err(|e| e.to_string())
    }
}
