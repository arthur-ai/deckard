#!/bin/sh
# deckard agent-guard (installed by Deckard; remove it from Deckard's Agents page)
COMMAND || { echo "Deckard guard blocked this call or failed." >&2; exit 2; }
