#!/bin/sh
# MetaX device discovery via mx-smi.
# Outputs one STATUS row followed by zero or more DEVICE rows.

set -eu

COLLECTOR="metax"
VENDOR="metax"

find_mx_smi() {
    if command -v mx-smi >/dev/null 2>&1; then
        candidate=$(command -v mx-smi)
        case "$candidate" in
            /*)
                if [ -x "$candidate" ]; then
                    printf '%s\n' "$candidate"
                    return 0
                fi
                ;;
        esac
    fi
    for candidate in \
        /usr/bin/mx-smi \
        /usr/local/bin/mx-smi \
        /opt/maca/bin/mx-smi \
        /usr/local/maca/bin/mx-smi
    do
        if [ -x "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done
    return 1
}

if [ "${MX_SMI+x}" = x ]; then
    if [ -z "$MX_SMI" ] || [ ! -x "$MX_SMI" ]; then
        printf 'STATUS\t1\tnot_available\t%s\t%s\tconfigured MX_SMI is not executable\n' \
            "$VENDOR" "$COLLECTOR"
        exit 0
    fi
else
    MX_SMI=$(find_mx_smi || true)
fi

if [ -z "${MX_SMI:-}" ]; then
    printf 'STATUS\t1\tnot_available\t%s\t%s\tmx-smi not found or not executable\n' \
        "$VENDOR" "$COLLECTOR"
    exit 0
fi

LIST_OUTPUT="/tmp/lightai-metax-list.$$.txt"
SUMMARY_OUTPUT="/tmp/lightai-metax-summary.$$.txt"
ERROR_OUTPUT="/tmp/lightai-metax-error.$$.txt"
trap 'rm -f "$LIST_OUTPUT" "$SUMMARY_OUTPUT" "$ERROR_OUTPUT"' EXIT HUP INT TERM

if ! "$MX_SMI" -L >"$LIST_OUTPUT" 2>"$ERROR_OUTPUT"; then
    message=$(tr '\t\r\n' '   ' <"$ERROR_OUTPUT" | cut -c 1-240)
    printf 'STATUS\t1\terror\t%s\t%s\tmx-smi -L failed: %s\n' \
        "$VENDOR" "$COLLECTOR" "$message"
    exit 0
fi

summary_warning=""
if ! "$MX_SMI" >"$SUMMARY_OUTPUT" 2>"$ERROR_OUTPUT"; then
    summary_warning="; summary unavailable"
    : >"$SUMMARY_OUTPUT"
fi

driver_version=$(
    awk -F 'Kernel Mode Driver Version:' '
        NF > 1 {
            value = $2
            sub(/[[:space:]]*\|.*$/, "", value)
            gsub(/^[[:space:]]+|[[:space:]]+$/, "", value)
            print value
            exit
        }
    ' "$SUMMARY_OUTPUT"
)
device_count=$(awk '/^[[:space:]]*GPU#[0-9]+[[:space:]]/ { count++ } END { print count + 0 }' "$LIST_OUTPUT")

if [ "$device_count" -eq 0 ]; then
    printf 'STATUS\t1\tpartial\t%s\t%s\tmx-smi available but no MetaX devices parsed%s\n' \
        "$VENDOR" "$COLLECTOR" "$summary_warning"
    exit 0
fi

printf 'STATUS\t1\tok\t%s\t%s\tmx-smi available; devices=%s%s\n' \
    "$VENDOR" "$COLLECTOR" "$device_count" "$summary_warning"

awk -v vendor="$VENDOR" -v driver="$driver_version" '
    /^[[:space:]]*GPU#[0-9]+[[:space:]]/ {
        line = $0
        sub(/^[[:space:]]*/, "", line)
        split(line, fields, /[[:space:]]+/)
        gpu_index = fields[1]
        sub(/^GPU#/, "", gpu_index)
        name = fields[2]
        pci = fields[3]
        state = fields[4]
        uuid = ""
        if (line ~ /UUID:[[:space:]]*/) {
            uuid = line
            sub(/^.*UUID:[[:space:]]*/, "", uuid)
            sub(/\).*$/, "", uuid)
        }
        if (uuid != "" && uuid != "[N/A]") {
            key = "metax:" uuid
        } else if (pci != "" && pci != "[N/A]") {
            key = "metax:pci:" pci
        } else {
            key = "metax:index:" gpu_index
        }
        message = "state=" state "; source=mx-smi -L"
        printf "DEVICE\t1\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n", \
            key, vendor, gpu_index, name, uuid, pci, driver, message
    }
' "$LIST_OUTPUT"
