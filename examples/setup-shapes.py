#!/usr/bin/env python3
"""Generate synthetic .NET solutions of different shapes, for design iteration on the
architecture level (so it isn't tuned to eShopOnWeb alone).

Each shape is a git repo under scratch/shapes/<name> with one .csproj per project and
one C# file per project whose types use the projects it depends on. `refs` become
<ProjectReference>s; `uses` become actual type usage (name: count). A use without a
ref, and not reachable through refs, shows as undeclared; a ref without a use as
declared-but-unused.

Usage: examples/setup-shapes.py   (recreates scratch/shapes from scratch)
"""

import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent / "scratch" / "shapes"


def project(name, refs=(), uses=None, tests=False, types=3):
    """A project; `uses` defaults to using every ref once."""
    return {
        "name": name,
        "refs": list(refs),
        "uses": dict(uses) if uses is not None else {r: 1 for r in refs},
        "dir": ("tests/" if tests else "src/") + name,
        "types": types,
    }


TINY = [
    project("Core", types=6),
    project("Data", ["Core"], {"Core": 4}),
    project("Api", ["Core", "Data"], {"Core": 3, "Data": 2}),
]

ENTERPRISE = [
    project("Shared.Kernel", types=8),
    project("Domain", ["Shared.Kernel"], {"Shared.Kernel": 12}, types=20),
    project("Contracts", ["Shared.Kernel"], {"Shared.Kernel": 2}, types=14),
    project(
        "Application",
        ["Domain", "Contracts"],
        {"Domain": 30, "Contracts": 9, "Shared.Kernel": 6},
        types=24,
    ),
    project(
        "Infrastructure.Persistence",
        ["Application"],
        {"Application": 8, "Domain": 18},
        types=12,
    ),
    project("Infrastructure.Messaging", ["Application"], {"Application": 5, "Contracts": 4}),
    project("Infrastructure.Identity", ["Application"], {"Application": 3}),
    project(
        "Infrastructure.Payments",
        ["Application", "Domain"],
        {"Application": 4, "Domain": 3, "Shared.Kernel": 1},
    ),
    project(
        "Api",
        [
            "Application",
            "Contracts",
            "Infrastructure.Persistence",
            "Infrastructure.Messaging",
            "Infrastructure.Identity",
            "Infrastructure.Payments",
        ],
        {
            "Application": 22,
            "Contracts": 15,
            "Infrastructure.Persistence": 2,
            "Infrastructure.Messaging": 1,
            "Infrastructure.Identity": 1,
            "Infrastructure.Payments": 1,
        },
        types=18,
    ),
    project(
        "Admin.Web",
        ["Application", "Infrastructure.Persistence", "Infrastructure.Identity", "Contracts"],
        {"Application": 10, "Infrastructure.Persistence": 1, "Infrastructure.Identity": 1},
        types=15,
    ),
    project(
        "Worker",
        ["Application", "Infrastructure.Messaging", "Infrastructure.Persistence"],
        {"Application": 6, "Infrastructure.Messaging": 3, "Infrastructure.Persistence": 1},
    ),
    project("Gateway", ["Contracts"], {"Contracts": 5}),
    project("Client.Sdk", ["Contracts"], {"Contracts": 11}, types=7),
    project("TestUtils", ["Domain", "Application"], tests=True),
    project("Domain.Tests", ["Domain", "TestUtils"], {"Domain": 25, "TestUtils": 4}, tests=True),
    project(
        "Application.Tests",
        ["Application", "TestUtils"],
        {"Application": 20, "TestUtils": 6, "Domain": 8},
        tests=True,
    ),
    project("Api.Tests", ["Api", "TestUtils"], {"Api": 9, "TestUtils": 2}, tests=True),
    project(
        "Persistence.Tests",
        ["Infrastructure.Persistence", "TestUtils"],
        {"Infrastructure.Persistence": 7, "Domain": 3},
        tests=True,
    ),
    project("Worker.Tests", ["Worker"], {"Worker": 4}, tests=True),
    project(
        "Architecture.Tests",
        ["Api", "Admin.Web", "Worker", "Gateway"],
        {"Api": 1, "Admin.Web": 1, "Worker": 1, "Gateway": 1, "Domain": 1, "Application": 1},
        tests=True,
    ),
]

TANGLED = [
    project("Common", types=5),
    project("Billing", ["Common"], {"Common": 3, "Orders": 2}),  # Orders: undeclared, cycle
    project("Orders", ["Billing", "Common"], {"Billing": 6, "Common": 2}),
    project("Shipping", ["Common"], {"Common": 1, "Orders": 4}),  # Orders: undeclared
    project("Reporting", ["Orders", "Legacy"], {"Orders": 3}),  # Legacy: declared, unused
    project("Legacy", ["Common"], {"Common": 1}),
    project("Web", ["Orders", "Shipping", "Reporting"], {"Orders": 5, "Shipping": 2, "Reporting": 1}),
]

SHAPES = {"tiny": TINY, "enterprise": ENTERPRISE, "tangled": TANGLED}


def ident(name):
    return name.replace(".", "")


def csproj(proj, by_name):
    refs = "".join(
        f'    <ProjectReference Include="{rel(proj, by_name[r])}" />\n' for r in proj["refs"]
    )
    # Real test projects reference the test SDK; a shared test-helpers library doesn't.
    if proj["dir"].startswith("tests/") and proj["name"].endswith("Tests"):
        refs += '    <PackageReference Include="Microsoft.NET.Test.Sdk" Version="17.8.0" />\n'

    group = f"  <ItemGroup>\n{refs}  </ItemGroup>\n" if refs else ""
    return (
        '<Project Sdk="Microsoft.NET.Sdk">\n'
        "  <PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup>\n"
        f"{group}</Project>\n"
    )


def rel(proj, target):
    up = "../" * len(Path(proj["dir"]).parts)
    return f"{up}{target['dir']}/{target['name']}.csproj".replace("/", "\\")


def source(proj):
    usings = "".join(f"using {u};\n" for u in proj["uses"])
    classes = []
    for i in range(proj["types"]):
        fields = []
        if i == 0:
            for used, count in proj["uses"].items():
                fields += [
                    f"    public {ident(used)}Type{n % 3} F{ident(used)}{n};"
                    for n in range(count)
                ]
        body = "\n".join(fields)
        classes.append(f"public class {ident(proj['name'])}Type{i}\n{{\n{body}\n}}\n")
    return f"{usings}\nnamespace {proj['name']};\n\n" + "\n".join(classes)


def generate(name, projects):
    dest = ROOT / name
    by_name = {p["name"]: p for p in projects}
    for proj in projects:
        d = dest / proj["dir"]
        d.mkdir(parents=True, exist_ok=True)
        (d / f"{proj['name']}.csproj").write_text(csproj(proj, by_name))
        (d / f"{ident(proj['name'])}.cs").write_text(source(proj))
    git = ["git", "-C", str(dest)]
    subprocess.run([*git, "init", "-q"], check=True)
    subprocess.run([*git, "add", "-A"], check=True)
    subprocess.run(
        [*git, "-c", "user.name=Concede Demo", "-c", "user.email=demo@example.com",
         "-c", "commit.gpgsign=false", "commit", "-qm", f"{name} shape"],
        check=True,
    )
    print(f"scratch/shapes/{name}: {len(projects)} projects")


if __name__ == "__main__":
    shutil.rmtree(ROOT, ignore_errors=True)
    for shape, projects in SHAPES.items():
        generate(shape, projects)
