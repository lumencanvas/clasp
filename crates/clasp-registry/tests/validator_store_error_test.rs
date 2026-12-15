//! A store that cannot be read makes a token uncheckable for now, not
//! invalid: a client told its token is invalid stops reconnecting.

use async_trait::async_trait;
use clasp_core::security::{TokenValidator, ValidationResult};
use clasp_registry::{
    generate_token, Entity, EntityId, EntityKeypair, EntityStatus, EntityStore, EntityValidator,
    RegistryError, Result,
};
use std::sync::Arc;

struct Down;

fn down<T>() -> Result<T> {
    Err(RegistryError::StorageError(
        "database is locked".to_string(),
    ))
}

#[async_trait]
impl EntityStore for Down {
    async fn create(&self, _: &Entity) -> Result<()> {
        down()
    }
    async fn get(&self, _: &EntityId) -> Result<Option<Entity>> {
        down()
    }
    async fn find_by_public_key(&self, _: &[u8]) -> Result<Option<Entity>> {
        down()
    }
    async fn find_by_tag(&self, _: &str) -> Result<Vec<Entity>> {
        down()
    }
    async fn find_by_namespace(&self, _: &str) -> Result<Vec<Entity>> {
        down()
    }
    async fn list(&self, _: usize, _: usize) -> Result<Vec<Entity>> {
        down()
    }
    async fn update(&self, _: &Entity) -> Result<()> {
        down()
    }
    async fn update_status(&self, _: &EntityId, _: EntityStatus) -> Result<()> {
        down()
    }
    async fn delete(&self, _: &EntityId) -> Result<bool> {
        down()
    }
    async fn count(&self) -> Result<usize> {
        down()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_store_error_leaves_the_token_unchecked() {
    let validator = EntityValidator::new(Arc::new(Down));
    let token = generate_token(&EntityKeypair::generate().unwrap()).unwrap();
    match validator.validate(&token) {
        ValidationResult::Unavailable(reason) => assert!(reason.contains("locked"), "{reason}"),
        other => panic!("expected Unavailable, got {other:?}"),
    }
}
