#!/usr/bin/env bash
# shellcheck source=.matrix_env.sh
# matrix: inline
# matrix: end-of-options=--
grep ${ignore_case} ${invert} ${text}
