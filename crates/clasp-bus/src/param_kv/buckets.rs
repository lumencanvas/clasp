//! Opening one param bucket without undoing what an operator set on it.

use async_nats::jetstream::{self, context::KeyValueErrorKind, kv};
use tracing::{info, warn};

use crate::bus::{BusError, BusResult};

/// The bucket `wanted` names: the one that exists, with its settings as they
/// are, or a new one made to `wanted`.
///
/// Every pod opens the buckets when it starts. Bringing each one to this
/// pod's settings would let one pod started with other flags change them
/// for the whole cluster, and would undo what an operator set on a bucket
/// (more replicas, a byte limit). The one setting a pod needs is per-key
/// TTLs, which its writes use: a bucket without them gets them.
pub(super) async fn open(context: &jetstream::Context, wanted: kv::Config) -> BusResult<kv::Store> {
    let bucket = wanted.bucket.clone();
    let failed = |e: String| BusError::Connection(format!("param bucket {bucket}: {e}"));
    match context.get_key_value(bucket.as_str()).await {
        Ok(store) => {
            let held = &store.stream.cached_info().config;
            if !held.allow_message_ttl {
                info!("Param bucket {}: turning on per-key TTLs", bucket);
                let ttl_on = kv::Config {
                    storage: held.storage,
                    num_replicas: held.num_replicas.max(1),
                    max_bytes: held.max_bytes,
                    max_age: held.max_age,
                    max_value_size: held.max_message_size,
                    ..wanted
                };
                return context
                    .update_key_value(ttl_on)
                    .await
                    .map_err(|e| failed(e.to_string()));
            }
            if held.num_replicas != wanted.num_replicas {
                warn!(
                    "Param bucket {} has {} replica(s), not the {} asked for; left as it is",
                    bucket, held.num_replicas, wanted.num_replicas
                );
            }
            Ok(store)
        }
        Err(e) if e.kind() == KeyValueErrorKind::GetBucket => {
            match context.create_key_value(wanted.clone()).await {
                Ok(store) => Ok(store),
                // Another pod may have made it first.
                Err(create) => context
                    .get_key_value(bucket.as_str())
                    .await
                    .map_err(|_| failed(create.to_string())),
            }
        }
        Err(e) => Err(failed(e.to_string())),
    }
}
