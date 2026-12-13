/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;

#[tokio::test]
async fn whitespace_only_query_fast_bails_without_hitting_network() {
    let dummy_addr: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let dummy_path = Path::new("/dummy");
    let result =
        symbol_search_across_projects(dummy_addr, dummy_path, "   \t \n  ", None, 30).await;
    assert!(result.is_ok());
    assert!(result.unwrap().is_empty());

    let result2 = symbol_search_across_projects(dummy_addr, dummy_path, "", None, 30).await;
    assert!(result2.is_ok());
    assert!(result2.unwrap().is_empty());
}
