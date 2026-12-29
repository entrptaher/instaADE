# Runs under instabox exec (bash). Any unreadable tree or Git error blocks deletion.
set -eu
roots=("$HOME")
if [[ -d /data && "$HOME" != /data ]]; then
  roots+=(/data)
fi
list=$(mktemp)
trap 'rm -f -- "$list"' EXIT
find "${roots[@]}" -name .git -print0 -prune >"$list"
while IFS= read -r -d '' dotgit; do
  r=${dotgit%/.git}
  [[ "$(git -C "$r" rev-parse --is-inside-work-tree)" == true ]] || exit 1
  changes=$(git -C "$r" status --porcelain --untracked-files=all --ignore-submodules=none)
  if [[ -n "$changes" ]]; then
    echo "uncommitted changes in $r"
    exit 1
  fi
  local_only=$(git -C "$r" rev-list --max-count=1 --all --not --remotes)
  if [[ -n "$local_only" ]]; then
    echo "unpushed commits in $r"
    exit 1
  fi
done <"$list"
echo instaade-checked-clean
