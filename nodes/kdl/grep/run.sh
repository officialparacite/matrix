#!/usr/bin/env bash
# shellcheck source=.matrix_env.sh
# matrix: inline
# matrix: end-of-options=--
# shellcheck disable=SC2086
grep ${ignore_case} ${invert} ${text}
