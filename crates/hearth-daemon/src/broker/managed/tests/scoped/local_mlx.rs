#![cfg(target_os = "macos")]

#[tokio::test]
#[ignore = "local MLX fixture only, requires matching CLI binaries and a prepared offline model cache"]
async fn local_mlx_recordings_replay_across_two_disposable_guilds() {
    super::recordings::both_directions().await;
}
