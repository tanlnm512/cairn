//! The OKF bundle as the concept store the embedding passes read.

use cairn_build::embeddings::{ConceptSource, ConceptText};
use cairn_query::tools_km::Bundle;

pub struct BundleConcepts<'a>(pub &'a Bundle);

impl ConceptSource for BundleConcepts<'_> {
    fn list(&self, prefix: &str) -> Vec<String> {
        self.0.list_concepts(Some(prefix))
    }

    fn read(&self, concept_id: &str) -> Option<ConceptText> {
        let concept = self.0.read_concept(concept_id).ok()?;
        Some(ConceptText {
            title: concept.title,
            description: concept.description,
            body: concept.body,
        })
    }

    fn exists(&self, concept_id: &str) -> Option<bool> {
        Some(self.0.concept_file(concept_id).ok()?.exists())
    }
}
