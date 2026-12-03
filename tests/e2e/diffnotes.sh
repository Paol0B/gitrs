#!/bin/sh
# Inline MR comments stay anchored across pushes (spec §11.2): a comment on a line that moves is
# re-anchored to the new diff, one whose line disappears keeps its original SHAs (= outdated).
#   GITRS_URL=https://localhost:8443 GIT_SSL_CAINFO=ca.crt GITRS_TOKEN=<PAT> ./diffnotes.sh <user/project>
set -eu
URL=${GITRS_URL:-https://localhost:8443}
P=$1
ID=$(printf %s "$P" | sed 's,/,%2F,g')
A="$URL/api/v4/projects/$ID"
api() { curl -sf ${GIT_SSL_CAINFO:+--cacert "$GIT_SSL_CAINFO"} -H "PRIVATE-TOKEN: $GITRS_TOKEN" -H 'Content-Type: application/json' "$@"; }
field() { python3 -c "import json,sys; print(eval('json.load(sys.stdin)' + sys.argv[1]))" "$1"; }
note() { api "$A/merge_requests/$MR/discussions" | python3 -c 'import json,sys; n=[n for d in json.load(sys.stdin) for n in d["notes"] if n["type"]=="DiffNote"][0]; print(n["position"]["new_line"], n["position"]["head_sha"])'; }

W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
host=${URL#https://}
git clone -q "https://oauth2:$GITRS_TOKEN@$host/$P.git" "$W/r"
cd "$W/r"
git config user.email t@example.invalid && git config user.name Test
B=notes-$(date +%s)
git checkout -qb "$B"
printf 'a\nb\nTARGET\nc\n' > notes.txt && git add notes.txt && git commit -qm "add notes.txt" && git push -q origin "$B" 2>/dev/null
MR=$(api -X POST -d "{\"source_branch\":\"$B\",\"target_branch\":\"main\",\"title\":\"diff notes\"}" "$A/merge_requests" | field '["iid"]')
REFS=$(api "$A/merge_requests/$MR" | python3 -c 'import json,sys; print(json.dumps(json.load(sys.stdin)["diff_refs"]))')
BODY=$(python3 -c "import json,sys; d=json.loads(sys.argv[1]); d.update(position_type='text', old_path='notes.txt', new_path='notes.txt', new_line=3); print(json.dumps({'body':'about TARGET','position':d}))" "$REFS")
api -X POST -d "$BODY" "$A/merge_requests/$MR/discussions" > /dev/null
set -- $(note)
[ "$1" = 3 ] && echo "ok - inline comment created on line 3"

printf 'new\na\nb\nTARGET\nc\n' > notes.txt && git commit -qam "shift" && git push -q origin "$B" 2>/dev/null
sleep 2
HEAD=$(api "$A/merge_requests/$MR" | field '["diff_refs"]["head_sha"]')
set -- $(note)
[ "$1" = 4 ] && [ "$2" = "$HEAD" ] && echo "ok - comment follows its line to 4 and the new head"

printf 'new\na\nb\nc\n' > notes.txt && git commit -qam "remove TARGET" && git push -q origin "$B" 2>/dev/null
sleep 2
NEW=$(api "$A/merge_requests/$MR" | field '["diff_refs"]["head_sha"]')
set -- $(note)
[ "$2" = "$HEAD" ] && [ "$2" != "$NEW" ] && echo "ok - comment on a removed line keeps its original SHAs (outdated)"
