//! Outside a running application the helper returns an error instead of panicking.

use media_library_for_rust_laravel::media_library;
use package_toolkit_for_rust_laravel::app::NoApplication;

#[tokio::test]
async fn the_helper_errors_outside_an_application() {
    let Err(error) = media_library().await else {
        panic!("media_library() outside an application must fail");
    };
    assert!(error.downcast_ref::<NoApplication>().is_some());
}
