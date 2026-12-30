# v1.sh: do the rows of cases.py and the recipes run? With the released 0.7.1 program (no build). Prints every refusal; exit 1 when a row fails.
R=$PWD; mkdir -p out; cd /tmp; curl -fsSL --retry 3 https://github.com/PartiiGames/meshforge/releases/download/v0.7.1/meshforge-0.7.1-x86_64-unknown-linux-gnu.tar.gz | tar xz || exit 2
B=$(find /tmp/meshforge* -name meshforge -type f | head -1); $B --version || exit 2; python3 $HOME/vm/cases.py $R /tmp/cs || exit 2
bad=0; for f in /tmp/cs/*.json; do n=$(basename $f .json); s=$(date +%s%N); $B apply $f --max-faces 9000000 --max-total-faces 30000000 > /tmp/o 2>/tmp/e; rc=$?; ms=$(( ($(date +%s%N)-s)/1000000 ))
 if [ $rc = 0 ]; then echo "ok $n $ms ms $(grep -o '"warnings":\["[^"]*' /tmp/o | head -2 | cut -c13-150 | tr '\n' ' ')"; else echo "BAD $n rc=$rc $(tail -3 /tmp/e | cut -c1-420 | tr '\n' ' ')"; bad=1; fi; done
exit $bad
