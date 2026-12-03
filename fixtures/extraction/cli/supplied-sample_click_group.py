import click


@click.group()
def cli():
    """Note manager."""


@cli.command()
@click.option("--title", required=True)
def add(title):
    """Add a note."""
    click.echo(f"added {title}")


@cli.command("rm")
def remove():
    """Remove a note."""
    click.echo("removed")


@cli.command()
def list_notes():
    """List notes."""
    click.echo("notes")


if __name__ == "__main__":
    cli()
