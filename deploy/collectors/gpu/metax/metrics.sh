#!/bin/sh
# MetaX device metrics via mx-smi.
# Outputs one STATUS row followed by zero or more METRIC rows.

set -eu

COLLECTOR="metax"
VENDOR="metax"

find_mx_smi() {
    for candidate in /usr/bin/mx-smi /usr/local/bin/mx-smi; do
        if [ -x "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done
    command -v mx-smi 2>/dev/null || return 1
}

MX_SMI=$(find_mx_smi || true)
if [ -z "$MX_SMI" ] || [ ! -x "$MX_SMI" ]; then
    printf 'STATUS\t1\tnot_available\t%s\t%s\tmx-smi not found or not executable\n' \
        "$VENDOR" "$COLLECTOR"
    exit 0
fi

LIST_OUTPUT="/tmp/lightai-metax-list.$$.txt"
SUMMARY_OUTPUT="/tmp/lightai-metax-summary.$$.txt"
METRIC_OUTPUT="/tmp/lightai-metax-metrics.$$.txt"
ERROR_OUTPUT="/tmp/lightai-metax-error.$$.txt"
trap 'rm -f "$LIST_OUTPUT" "$SUMMARY_OUTPUT" "$METRIC_OUTPUT" "$ERROR_OUTPUT"' EXIT HUP INT TERM

if ! "$MX_SMI" -L >"$LIST_OUTPUT" 2>"$ERROR_OUTPUT"; then
    message=$(tr '\t\r\n' '   ' <"$ERROR_OUTPUT" | cut -c 1-240)
    printf 'STATUS\t1\terror\t%s\t%s\tmx-smi -L failed: %s\n' \
        "$VENDOR" "$COLLECTOR" "$message"
    exit 0
fi

if ! "$MX_SMI" >"$SUMMARY_OUTPUT" 2>"$ERROR_OUTPUT"; then
    message=$(tr '\t\r\n' '   ' <"$ERROR_OUTPUT" | cut -c 1-240)
    printf 'STATUS\t1\terror\t%s\t%s\tmx-smi summary failed: %s\n' \
        "$VENDOR" "$COLLECTOR" "$message"
    exit 0
fi

awk -F '|' '
    function trim(value) {
        gsub(/^[[:space:]]+|[[:space:]]+$/, "", value)
        return value
    }

    FNR == NR && /^GPU#[0-9]+[[:space:]]/ {
        split($0, list_fields, /[[:space:]]+/)
        gpu_index = list_fields[1]
        sub(/^GPU#/, "", gpu_index)
        uuid = $0
        sub(/^.*UUID:[[:space:]]*/, "", uuid)
        sub(/\).*$/, "", uuid)
        keys[gpu_index] = uuid != "" ? "metax:" uuid : "metax:index-" gpu_index
        next
    }

    /^\|[[:space:]]*[0-9]+[[:space:]]+MetaX/ {
        board = trim($2)
        split(board, board_fields, /[[:space:]]+/)
        current_index = board_fields[1]

        utilization = trim($5)
        split(utilization, utilization_fields, /[[:space:]]+/)
        current_utilization = utilization_fields[1]
        gsub(/%/, "", current_utilization)
        next
    }

    current_index != "" && /^\|[[:space:]]*[0-9.]+W[[:space:]]*\// {
        power = trim($2)
        split(power, power_fields, /[[:space:]]+/)
        power_value = power_fields[1]
        gsub(/W/, "", power_value)

        temperature = trim($3)
        split(temperature, temperature_fields, /[[:space:]]+/)
        temperature_value = temperature_fields[1]
        gsub(/C/, "", temperature_value)

        memory = trim($4)
        split(memory, memory_fields, /[[:space:]\/]+/)
        memory_used = memory_fields[1]
        memory_total = memory_fields[2]
        memory_free = memory_total - memory_used

        state = trim($5)
        health = state == "Available" ? "ok" : "warning"
        key = keys[current_index]
        if (key == "") {
            key = "metax:index-" current_index
        }
        message = "state=" state "; source=mx-smi summary"

        printf "METRIC\t1\t%s\t%s\t%s\t%s\t%s\t\t%s\t%s\t%s\t%s\n", \
            key, memory_total, memory_used, memory_free, current_utilization, \
            temperature_value, power_value, health, message
        current_index = ""
        current_utilization = ""
    }
' "$LIST_OUTPUT" "$SUMMARY_OUTPUT" >"$METRIC_OUTPUT"

metric_count=$(awk '/^METRIC\t/ { count++ } END { print count + 0 }' "$METRIC_OUTPUT")
if [ "$metric_count" -eq 0 ]; then
    printf 'STATUS\t1\tpartial\t%s\t%s\tmx-smi available but no metric rows parsed\n' \
        "$VENDOR" "$COLLECTOR"
    exit 0
fi

printf 'STATUS\t1\tok\t%s\t%s\tparsed metrics for %s device(s)\n' \
    "$VENDOR" "$COLLECTOR" "$metric_count"
cat "$METRIC_OUTPUT"
