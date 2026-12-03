#!/bin/sh
# tiny note manager: dispatch on the first argument
case "$1" in
  add|a)
    echo "adding $2"
    ;;
  remove)
    echo "removing $2"
    ;;
  list)
    echo "listing"
    ;;
  *)
    echo "usage: $0 {add|remove|list}" >&2
    exit 1
    ;;
esac
