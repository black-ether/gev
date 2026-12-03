import click


@click.command()
@click.option("--count", default=1, help="how many times")
@click.option("--name", prompt="Your name", help="who to greet")
@click.option("-v", "--verbose", is_flag=True, help="noisy output")
def hello(count, name, verbose):
    click.echo(f"Hello {name} x{count}")


if __name__ == "__main__":
    hello()
