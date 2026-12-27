use super::*;

fn sample_claims(scope: GrantScope, exp_unix: u64) -> WorkerGrantClaims {
    WorkerGrantClaims {
        conductor_id: "cond-1".to_owned(),
        worker_id: "w_abc".to_owned(),
        scope,
        exp_unix,
    }
}

#[test]
fn mint_and_verify_round_trip() {
    let claims = sample_claims(GrantScope::Admin, 2_000);
    let token = mint_grant("super-secret", &claims).unwrap();
    let verified = verify_grant("super-secret", &token, 1_500, GrantScope::Read).unwrap();
    assert_eq!(verified, claims);
    verify_grant("super-secret", &token, 1_500, GrantScope::Admin).unwrap();
}

#[test]
fn read_scope_cannot_escalate_to_admin() {
    let claims = sample_claims(GrantScope::Read, 2_000);
    let token = mint_grant("super-secret", &claims).unwrap();
    verify_grant("super-secret", &token, 1_500, GrantScope::Read).unwrap();
    let err = verify_grant("super-secret", &token, 1_500, GrantScope::Admin).unwrap_err();
    assert!(err.to_string().contains("scope"));
}

#[test]
fn expired_and_tampered_tokens_are_rejected() {
    let claims = sample_claims(GrantScope::Read, 1_000);
    let token = mint_grant("super-secret", &claims).unwrap();
    let expired = verify_grant("super-secret", &token, 1_000, GrantScope::Read).unwrap_err();
    assert!(expired.to_string().contains("expired"));

    let wrong_secret = verify_grant("other-secret", &token, 500, GrantScope::Read).unwrap_err();
    assert!(wrong_secret.to_string().contains("signature"));

    let tampered = format!("a{token}");
    let bad = verify_grant("super-secret", &tampered, 500, GrantScope::Read).unwrap_err();
    assert!(bad.to_string().contains("signature"));
}
