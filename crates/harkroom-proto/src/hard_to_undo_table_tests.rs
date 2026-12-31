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
        "kubectl -n a replace -f b.yaml",
        "kubectl drain node-1",
    ] {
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
