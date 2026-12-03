import argparse


def main():
    parser = argparse.ArgumentParser(prog="notes")
    parser.add_argument("--verbose", action="store_true")
    sub = parser.add_subparsers(dest="cmd", required=True)
    sub.add_parser("add", help="Add a note")
    sub.add_parser("remove", help="Remove a note")
    sub.add_parser("list", help="List notes")
    args = parser.parse_args()
    print(args.cmd)


if __name__ == "__main__":
    main()
