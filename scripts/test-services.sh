#!/usr/bin/env bash
set -euo pipefail

# ── Integration test services ───────────────────────────────────────
# Starts throwaway Redis and Mailpit (SMTP) containers for the tests in
# tests/service_integrations.rs, which are #[ignore]d by default.
#
# Usage:
#   ./scripts/test-services.sh up     # start containers, print env vars
#   ./scripts/test-services.sh test   # start, run the ignored tests, stop
#   ./scripts/test-services.sh down   # stop and remove containers
#
# Ports can be overridden with IRONIC_IT_REDIS_PORT, IRONIC_IT_SMTP_PORT,
# and IRONIC_IT_MAILPIT_HTTP_PORT.
# ────────────────────────────────────────────────────────────────────

REDIS_IMAGE="${IRONIC_IT_REDIS_IMAGE:-redis:8-alpine}"
MAILPIT_IMAGE="${IRONIC_IT_MAILPIT_IMAGE:-axllent/mailpit:latest}"
REDIS_PORT="${IRONIC_IT_REDIS_PORT:-56380}"
SMTP_PORT="${IRONIC_IT_SMTP_PORT:-51025}"
MAILPIT_HTTP_PORT="${IRONIC_IT_MAILPIT_HTTP_PORT:-58025}"
REDIS_NAME="ironic-it-redis"
MAILPIT_NAME="ironic-it-mailpit"

env_vars() {
    echo "export IRONIC_TEST_REDIS_URL=redis://127.0.0.1:${REDIS_PORT}/"
    echo "export IRONIC_TEST_SMTP_PORT=${SMTP_PORT}"
    echo "export IRONIC_TEST_MAILPIT_URL=http://127.0.0.1:${MAILPIT_HTTP_PORT}"
}

wait_for() {
    local what="$1"; shift
    for _ in $(seq 1 50); do
        if "$@" >/dev/null 2>&1; then return 0; fi
        sleep 0.2
    done
    echo "error: $what did not become ready" >&2
    exit 1
}

up() {
    docker rm -f "$REDIS_NAME" "$MAILPIT_NAME" >/dev/null 2>&1 || true
    docker run -d --name "$REDIS_NAME" -p "127.0.0.1:${REDIS_PORT}:6379" "$REDIS_IMAGE" >/dev/null
    docker run -d --name "$MAILPIT_NAME" \
        -p "127.0.0.1:${SMTP_PORT}:1025" -p "127.0.0.1:${MAILPIT_HTTP_PORT}:8025" \
        "$MAILPIT_IMAGE" >/dev/null
    wait_for "Redis" docker exec "$REDIS_NAME" redis-cli ping
    wait_for "Mailpit" curl -fsS "http://127.0.0.1:${MAILPIT_HTTP_PORT}/api/v1/info"
    echo "Test services are up. Export:" >&2
    env_vars
}

down() {
    docker rm -f "$REDIS_NAME" "$MAILPIT_NAME" >/dev/null 2>&1 || true
    echo "Test services removed." >&2
}

case "${1:-}" in
    up) up ;;
    down) down ;;
    test)
        trap down EXIT
        eval "$(up)"
        cargo test --test service-integrations --features "idempotency,redis,mailer-smtp" -- --ignored --test-threads=1
        ;;
    *) echo "Usage: $0 up|down|test" >&2; exit 1 ;;
esac
