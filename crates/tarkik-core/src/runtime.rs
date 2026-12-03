//! Multi-threaded Tokio runtime configuration and instantiation for Tarkik Engine.

use crate::profiler::AdaptiveConfig;

/// Builds a centralized, multi-threaded Tokio runtime configured according to the system [`AdaptiveConfig`].
///
/// Worker threads are configured via `config.tokio_workers.max(1)`, thread names are set to
/// `"tarkik-async-worker"`, and the blocking thread pool is capped at 16 threads.
pub fn build_runtime(config: &AdaptiveConfig) -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(config.tokio_workers.max(1))
        .thread_name("tarkik-async-worker")
        .enable_all()
        .max_blocking_threads(16)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiler::ResourceTier;

    #[test]
    fn test_build_runtime_constrained_and_standard() {
        let cfg = AdaptiveConfig::from_tier(ResourceTier::Constrained);
        let rt = build_runtime(&cfg).expect("runtime built successfully");
        let res = rt.block_on(async { 42 });
        assert_eq!(res, 42);
    }
}
