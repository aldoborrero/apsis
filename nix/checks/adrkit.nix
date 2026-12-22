{ pkgs, ... }@args:
pkgs.runCommand "apsis-adr-check"
  {
    nativeBuildInputs = [
      (import ../packages/adrkit args)
      pkgs.jq
    ];
  }
  ''
    mkdir -p docs feature
    cp -r ${../../docs/adr} docs/adr
    cp -r ${../../.specify/extensions/adrkit/scripts} scripts
    chmod -R u+w scripts
    patchShebangs scripts
    export ADRKIT_FEATURE_DIR=feature
    echo '# Inspect Matroska metadata' > feature/plan.md
    adr lint
    for command in context check; do
      scripts/$command.sh crates/engine/src/media/validation/ebml.rs > result
      # check prefixes its JSON document with a section heading.
      grep -v '^==>' result | jq -e 'any(.governedBy[]; .recordId == "0001")'
    done
    scripts/context.sh crates/worker/src/run.rs > result
    jq -e 'all(.governedBy[]; .recordId != "0001")' result
    mkdir drafts
    ADRKIT_DIR=drafts scripts/draft.sh 'Test decision' > result
    test -f "$(jq -er .path result)"
    adr lint --dir drafts
    touch "$out"
  ''
