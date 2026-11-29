#!/bin/bash
# stage.sh <style> <jobdir>: worktree snapshot + one style (no bake.glb).
set -euo pipefail
S=$1; D=$2
WT=~/NonCloud/PAZA/Projects/games/meshforge-wt-hair2
H=~/NonCloud/PAZA/Projects/humanoid-lab/out/modelii-hair
mkdir -p $D
cp /Users/sterlinglong/k2-agents/modelii/.worktrees/hair2/tpl/run.sh $D/
(cd $WT && git archive --format=tar.gz -o $D/src.tar.gz HEAD && git rev-parse --short HEAD > $D/src.sha)
if [ "$S" != none ]; then
  (cd $H && tar czf $D/style.tar.gz $S/guides.json $S/scalp.json $S/forge_asset.json $S/forge.log $S/cast.spec.json $S/template_head.glb $S/template_bake.glb $S/hero.glb $S/game.glb)
fi
du -sh $D/*
cd $D && [ -d .git ] || { git init -q && git add run.sh && git -c user.name=modelii -c user.email=modelii@local commit -qm "hair2 runner"; }
