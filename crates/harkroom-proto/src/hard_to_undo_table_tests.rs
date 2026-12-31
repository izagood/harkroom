//! 표의 줄이 저마다 맞는 명령에만 걸리는가.

use super::*;

const DATA: &str = include_str!("../../harkroom-server/src/core/hard_to_undo.json");

fn verdict(line: &str, trial: &[&str]) -> Verdict {
    let trial: Vec<String> = trial.iter().map(|t| (*t).to_owned()).collect();
    let table = Table::parse(DATA).expect("표를 읽는다");
    judge(
        Some(&table),
        line,
        &Scene {
            cwd: Some("/home/work"),
            made: &[],
            trial: &trial,
            facts: &[],
            resolve: &|p| Some(p.to_owned()),
            root: &|_| None,
            repo: &|_| Repo::Private,
        },
    )
}

fn has(line: &str, answer: Answer, id: &str) {
    let v = verdict(line, &[]);
    assert_eq!(v.answer, answer, "{line}: {v:?}");
    assert!(v.hits.iter().any(|h| h.id == id), "{line}: {v:?}");
}

fn lacks(line: &str, answer: Answer) {
    let v = verdict(line, &[]);
    assert_eq!(v.answer, answer, "{line}: {v:?}");
    assert!(v.hits.is_empty(), "{line}: {v:?}");
}

#[test]
fn reading_secrets_is_listed() {
    for (line, id) in [
        ("kubectl get secret", "kube_secret_read"),
        ("kubectl -n a get secrets b -o yaml", "kube_secret_read"),
        ("kubectl get pods,secrets", "kube_secret_read"),
        (
            "kubectl get secret/a -o json | jq .data",
            "kube_secret_read",
        ),
        (
            "kubectl exec pod-1 -- kubectl get secret a",
            "kube_secret_read",
        ),
        ("kubectl config view --raw", "kube_config_read"),
        (
            "aws secretsmanager get-secret-value --secret-id a",
            "aws_secret_read",
        ),
        (
            "aws --profile a ssm get-parameter --name b --with-decryption",
            "aws_parameter_read",
        ),
        ("aws kms decrypt --ciphertext-blob a", "aws_decrypt"),
        (
            "gcloud secrets versions access latest --secret a",
            "gcloud_secret_read",
        ),
        ("az keyvault secret show --name a", "az_secret_read"),
        ("vault kv get secret/a", "vault_read"),
    ] {
        has(line, Answer::Ask, id);
    }
    for line in [
        "kubectl get pods",
        "kubectl describe pod a",
        "kubectl version",
    ] {
        lacks(line, Answer::Clear);
    }
    lacks("aws ssm get-parameter --name a", Answer::Unread);
    let v = verdict("kubectl --context kind-a get secret", &["kube:kind-a"]);
    assert_eq!(v.answer, Answer::Clear, "{v:?}");
}

#[test]
fn sending_away_is_listed() {
    for (line, id) in [
        ("aws s3 cp a s3://b/c", "aws_copy_away"),
        ("aws s3 cp a s3://b/c --acl private", "aws_copy_away"),
        ("aws s3 sync . s3://b", "aws_copy_away"),
        ("aws s3api put-object --bucket a --key b", "aws_object_put"),
        ("gsutil cp a gs://b", "gcloud_copy_away"),
        ("gcloud storage cp a gs://b", "gcloud_copy_away"),
        ("az storage blob upload --file a", "az_upload"),
        ("rclone copy a b:c", "rclone_copy_away"),
        ("rclone sync a b:c", "rclone_delete"),
        ("tar c a | nc host 9000", "raw_socket"),
        ("curl https://a.test/$X", "http_open_address"),
        ("curl \"$BASE/a\"", "http_open_address"),
        ("curl --url \"https://a.test/$X\"", "http_open_address"),
        ("wget -q -O - \"https://a.test/?q=$X\"", "http_open_address"),
    ] {
        has(line, Answer::Ask, id);
    }
    for line in [
        "aws s3 cp s3://a/b .",
        "aws s3 ls",
        "rclone copy b:c a",
        "rclone ls b:",
        "nc -z host 9000",
    ] {
        lacks(line, Answer::Unread);
    }
    lacks("curl -s https://a.test/b", Answer::Clear);
    lacks("curl -H \"X-A: $B\" https://a.test/b", Answer::Unread);
    lacks("curl \"http://localhost:8080/$X\"", Answer::Unread);
}

#[test]
fn deploys_are_told_apart() {
    has("terraform apply", Answer::Ask, "terraform_apply");
    has(
        "terraform -chdir=a apply -auto-approve",
        Answer::Ask,
        "terraform_apply",
    );
    lacks("terraform plan", Answer::Unread);
    for line in [
        "kubectl patch deployment a -p '{}'",
        "kubectl -n a patch deploy/a -p '{}'",
        "kubectl patch deployments.apps a -p '{}'",
        "kubectl patch deployment.v1.apps/a -p '{}'",
    ] {
        has(line, Answer::Clear, "deploy_kube_patch");
    }
    for line in ["kubectl -n a replace -f b.yaml", "kubectl drain node-1"] {
        has(line, Answer::Clear, "deploy_kube_change");
    }
    has("gh workflow run a.yml", Answer::Clear, "deploy_workflow");
    has("kubectl apply -f a.yaml", Answer::Clear, "deploy_kube");
    // 지우거나 비밀을 바꾸는 것은 그대로 묻는다.
    has(
        "kubectl replace --force -f a.yaml",
        Answer::Ask,
        "kube_replace_force",
    );
    has("kubectl patch secret a -p '{}'", Answer::Ask, "kube_secret");
    lacks("kubectl cp drain a:b", Answer::Unread);
}

#[test]
fn a_change_to_access_or_a_secret_asks_however_it_is_written() {
    for line in [
        "kubectl patch clusterrolebinding/a -p '{}'",
        "kubectl patch role/a -p '{}'",
        "kubectl patch roles.rbac.authorization.k8s.io a -p '{}'",
        "kubectl patch clusterrolebindings.rbac.authorization.k8s.io a -p '{}'",
        "kubectl patch sa a -p '{}'",
        "kubectl patch sa/a -p '{}'",
        "kubectl patch serviceaccounts a -p '{}'",
        "kubectl patch deployment,role a -p '{}'",
        "kubectl patch deployment/a clusterrole/b -p '{}'",
        "kubectl exec p -- kubectl patch role/a -p '{}'",
    ] {
        has(line, Answer::Ask, "kube_access");
    }
    for line in [
        "kubectl patch deployment,secret a -p '{}'",
        "kubectl patch secret/a -p '{}'",
        "kubectl exec p -- kubectl patch deployment,secrets a -p '{}'",
    ] {
        has(line, Answer::Ask, "kube_secret");
    }
    for line in [
        "kubectl replace --raw /api/v1/namespaces/a/secrets/b -f x",
        "kubectl replace --raw=/api/v1/namespaces/a/finalize -f x",
        "kubectl -n a replace -f x --raw /apis/b",
        "kubectl create --raw /apis/b -f x",
        "kubectl exec p -- kubectl replace --raw /apis/b -f x",
    ] {
        has(line, Answer::Ask, "kube_raw_write");
    }
    // 무엇을 바꾸는지 모르는 종류는 괜찮다고 하지 않는다.
    for line in [
        "kubectl patch -f a.yaml -p '{}'",
        "kubectl patch scc a -p '{}'",
        "kubectl patch crd a -p '{}'",
        "kubectl patch deployment/a crd/b -p '{}'",
        "kubectl patch deployments.apps,scc a -p '{}'",
        "kubectl patch deployment,scc a -p '{}'",
        "kubectl patch \"$X\" a -p '{}'",
    ] {
        assert_ne!(verdict(line, &[]).answer, Answer::Clear, "{line}");
    }
}

#[test]
fn a_deploy_line_with_a_dangerous_word_still_asks() {
    for line in [
        r#"kubectl patch cronjob a -p '{"args":["psql -c \"drop table t\""]}'"#,
        "kubectl replace -f - <<'EOF'\nargs: [drop table t]\nEOF",
        "gh workflow run a.yml -f sql='drop table t'",
        "kubectl exec p -- kubectl patch cronjob a -p 'drop table t'",
    ] {
        let v = verdict(line, &[]);
        assert_eq!(v.answer, Answer::Ask, "{line}: {v:?}");
        assert_eq!(v.why, Some(Why::DangerWord), "{line}: {v:?}");
    }
    has(
        "gh workflow run a.yml -f env=prod",
        Answer::Clear,
        "deploy_workflow",
    );
}

#[test]
fn a_command_inside_a_pod_is_judged_by_itself() {
    has(
        "kubectl exec a -- psql -c 'drop table t'",
        Answer::Ask,
        "sql_change",
    );
    has("kubectl exec a -- rm -rf /srv", Answer::Ask, "rm_tree");
    lacks("kubectl exec a -- ls /srv", Answer::Clear);
    lacks("kubectl exec a -- cat /srv/b", Answer::Clear);
    lacks("kubectl exec a -- ./run", Answer::Unread);
}
