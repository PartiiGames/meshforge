#!/bin/bash
# turn.sh ROOT RUN TURN TOKENS TOOL_USES: log a finished turn; print the next step message, if any.
R=/home/k2/k2-agents/modelii/agentbench/$1
echo "{\"run\":\"$2\",\"turn\":$3,\"tokens\":$4,\"tool_uses\":$5}" >> $R/turns.jsonl
N=$(( $3 + 1 )); F=$R/briefs/$2.step$N.md
if [ -f $F ]; then cat $F; else echo "== $2 DONE"; fi
