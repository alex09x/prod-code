/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Dropping a checkout's copy on a node: a client hands back the copy a node keeps for a
//! checkout (`<folder>--<hash>`, with its `target/` and indexes), by its key. The key is the name
//! of the copy's directory in the node's storage; the node never creates anything to answer. A
//! gateway older than this message cannot decode it and stays silent, which the client reports as
//! "not supported".

use serde::{Deserialize, Serialize};

/// Asks the node to remove the main copy named `key`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DropWorkspaceRequest {
    /// The copy's directory name in the node's storage: `<folder>--<hash>`.
    pub key: String,
    /// How long to wait for a running session or command to end before answering busy;
    /// 0 answers busy at once.
    #[serde(default)]
    pub wait_secs: u64,
}

/// What became of the copy a [`DropWorkspaceRequest`] named.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DropOutcome {
    /// The copy was removed with its metadata.
    Removed,
    /// The node holds no copy with this key.
    #[default]
    NotFound,
    /// A session or a running command still uses the copy; nothing was touched.
    Busy,
    /// The key is not the key of a main copy; nothing was looked up.
    Refused,
    /// The copy could not be removed; the reason says why.
    Failed,
}

/// The node's answer to [`DropWorkspaceRequest`]: one per call.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DropWorkspaceResponse {
    pub outcome: DropOutcome,
    /// Legacy wire name for apparent bytes removed. Unix gateways exclude files
    /// linked elsewhere. This does not measure a change in free disk space.
    #[serde(default)]
    pub bytes_freed: u64,
    /// Why the answer is not `removed`, or a note on the removal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProdCodeCodec, WireMessage};
    use bytes::BytesMut;
    use tokio_util::codec::{Decoder, Encoder};

    fn through_a_frame(message: WireMessage) -> WireMessage {
        let mut codec = ProdCodeCodec::new();
        let mut buffer = BytesMut::new();
        codec.encode(message, &mut buffer).unwrap();
        codec.decode(&mut buffer).unwrap().expect("a whole frame")
    }

    #[test]
    fn drop_frames_round_trip_through_the_codec() {
        let request = WireMessage::DropWorkspaceRequest(DropWorkspaceRequest {
            key: "app--0123abcd".into(),
            wait_secs: 30,
        });
        assert_eq!(through_a_frame(request.clone()), request);

        for outcome in [
            DropOutcome::Removed,
            DropOutcome::NotFound,
            DropOutcome::Busy,
            DropOutcome::Refused,
            DropOutcome::Failed,
        ] {
            let answer = WireMessage::DropWorkspaceResponse(DropWorkspaceResponse {
                outcome,
                bytes_freed: 4096,
                reason: Some("why".into()),
            });
            assert_eq!(through_a_frame(answer.clone()), answer);
        }
    }

    #[test]
    fn drop_messages_carry_their_tags_and_snake_case_outcomes() {
        let text =
            serde_json::to_string(&WireMessage::DropWorkspaceResponse(DropWorkspaceResponse {
                outcome: DropOutcome::NotFound,
                ..Default::default()
            }))
            .unwrap();
        assert!(
            text.contains("\"type\":\"DropWorkspaceResponse\""),
            "{text}"
        );
        assert!(text.contains("\"outcome\":\"not_found\""), "{text}");
    }

    #[test]
    fn a_request_without_wait_secs_decodes_with_zero() {
        let request: WireMessage = serde_json::from_str(
            r#"{"type":"DropWorkspaceRequest","payload":{"key":"app--0123abcd"}}"#,
        )
        .unwrap();
        assert_eq!(
            request,
            WireMessage::DropWorkspaceRequest(DropWorkspaceRequest {
                key: "app--0123abcd".into(),
                wait_secs: 0,
            })
        );
        let answer: WireMessage = serde_json::from_str(
            r#"{"type":"DropWorkspaceResponse","payload":{"outcome":"busy"}}"#,
        )
        .unwrap();
        assert_eq!(
            answer,
            WireMessage::DropWorkspaceResponse(DropWorkspaceResponse {
                outcome: DropOutcome::Busy,
                bytes_freed: 0,
                reason: None,
            })
        );
    }
}
