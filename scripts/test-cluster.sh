#!/usr/bin/env bash
# Disposable Kubernetes integration test. Requires local Docker, k3d, kubectl,
# Python, Rust and the python:3.13-slim image. No default kubeconfig writes.
set -euo pipefail
umask 077
sandbox=$(mktemp -d)
export KUBECONFIG="$sandbox/cluster.yaml"
name="cvg-$(python3 -c 'import secrets; print(secrets.token_hex(6))')"
export CONVERGE_TEST_K3D="k3d-$name"
created=no
cleanup() {
    if [[ $created == yes ]]; then k3d cluster delete "$name"; fi
    rm -rf "$sandbox"
}
trap cleanup EXIT
docker image inspect python:3.13-slim >/dev/null
port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
k3d cluster create "$name" --no-lb --api-port "127.0.0.1:$port" \
    --kubeconfig-update-default=false --kubeconfig-switch-context=false \
    --k3s-arg '--disable=traefik,servicelb,metrics-server@server:0' --timeout 150s
created=yes
k3d kubeconfig get "$name" >"$KUBECONFIG"
platform=$(docker image inspect python:3.13-slim --format '{{.Os}}/{{.Architecture}}')
docker save --platform "$platform" python:3.13-slim |
    docker exec -i "k3d-$name-server-0" ctr -n k8s.io images import -
kubectl create namespace cvg-rehearsal
kubectl -n cvg-rehearsal create deployment demo --image=python:3.13-slim -- python -m http.server 8000
kubectl -n cvg-rehearsal rollout status deployment/demo --timeout=90s
cargo test --locked --test cluster -- --include-ignored
kubectl -n cvg-rehearsal create serviceaccount denied
python3 - <<'PY'
import json
import os
import subprocess
from pathlib import Path

config = json.loads(subprocess.check_output(["kubectl", "config", "view", "--raw", "--minify", "-o", "json"]))
token = subprocess.check_output(["kubectl", "-n", "cvg-rehearsal", "create", "token", "denied", "--duration=10m"], text=True)
config["users"][0]["user"] = {"token": token.strip()}
denied = Path(os.environ["KUBECONFIG"]).with_name("denied.json")
denied.write_text(json.dumps(config))
os.environ["KUBECONFIG"] = str(denied)
check = subprocess.run(["kubectl", "auth", "can-i", "get", "deployment", "-n", "cvg-rehearsal"], capture_output=True)
if check.stdout.strip() != b"no":
    raise RuntimeError("expected explicit RBAC denial")
result = subprocess.run(["cargo", "run", "--locked", "--quiet", "--", "cluster", "status", "--namespace",
                         "cvg-rehearsal", "--context", os.environ["CONVERGE_TEST_K3D"], "--deployment", "demo", "--json"],
                        capture_output=True)
if result.returncode != 5 or token.strip().encode() in result.stdout + result.stderr:
    raise RuntimeError("expected a redacted denial")
print("Denied service account verified")
PY
