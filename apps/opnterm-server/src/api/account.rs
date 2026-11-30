// SPDX-License-Identifier: AGPL-3.0-or-later
//! Account endpoints: `GET /v1/account/vault`.

use super::{AuthUser, State};
use crate::error::AppError;
use axum::Json;
use axum::extract::State as S;
use opnterm_proto::{B64, KdfParamsWire, VaultResponse};

pub async fn vault(S(state): S<State>, user: AuthUser) -> Result<Json<VaultResponse>, AppError> {
    let uid = user.uid;
    let v = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT vault_header, kdf_salt, kdf_m, kdf_t, kdf_p FROM users WHERE id = ?1",
                [&uid],
                |r| {
                    Ok(VaultResponse {
                        vault_header: B64(r.get(0)?),
                        salt: B64(r.get(1)?),
                        kdf: KdfParamsWire {
                            m_kib: r.get(2)?,
                            t: r.get(3)?,
                            p: r.get(4)?,
                        },
                    })
                },
            )?)
        })
        .await?;
    Ok(Json(v))
}
