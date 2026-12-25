//! `derived-build-output.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_workspace::agents::multi::derived_build_output::is_derived_build_output;

fn derived(paths: &[&str], want: bool) {
    for path in paths {
        assert_eq!(is_derived_build_output(path).unwrap(), want, "{path}");
    }
}

#[test]
fn counts_what_a_compiler_puts_in_bin_and_obj() {
    derived(
        &[
            "Tools/X/obj/Debug/a.dll",
            "Tools/X/obj/net8.0/a.dll",
            "Tools/X/obj/netstandard2.1/Core.AssemblyInfo.cs",
            "Tools/X/obj/project.assets.json",
            "Tools/X/obj/Core.csproj.nuget.g.props",
            "Tools/X/obj/Core.csproj.nuget.dgspec.json",
            "Tools/X/bin/Release/a.dll",
            "Tools/X/obj/Core.assets.cache",
            "Tools/X/obj/Core.csproj.FileListAbsolute.txt",
        ],
        true,
    );
}

#[test]
fn does_not_count_a_directory_that_merely_shares_the_name() {
    derived(
        &[
            "bin/tools.sh",
            "Assets/Scripts/Object.cs",
            "Assets/Models/obj/Hero.obj",
            "Assets/obj/terrain.cache",
            "Assets/Models/obj/Hero.cache",
            "Assets/obj/Windmill/body.fbx",
            "Assets/Data/obj/levels.dgspec.json",
            "Tools/X/bin/Custom/a.dll",
        ],
        false,
    );
}

#[test]
fn a_deliberately_authored_assembly_info_in_the_games_own_obj_folder_is_authored() {
    derived(
        &[
            "Assets/obj/Quillmoor.Runtime.AssemblyInfo.cs",
            "Assets/Modules/CoreModule/obj/Core.AssemblyInfo.cs",
        ],
        false,
    );
    derived(
        &[
            "Tools/X/obj/Debug/net8.0/Core.AssemblyInfo.cs",
            "Tools/X/obj/Debug/Core.AssemblyInfo.cs",
        ],
        true,
    );
}

#[test]
fn no_source_directly_under_obj_is_claimed_by_the_intermediate_name_list() {
    derived(
        &[
            "Assets/obj/Level.cs",
            "Assets/obj/Level.vb",
            "Assets/obj/Level.fs",
            "Assets/obj/project.assets.cs",
        ],
        false,
    );
}

#[test]
fn an_assembly_info_outside_any_obj_is_authored_wherever_it_lives() {
    derived(
        &[
            "Properties/AssemblyInfo.cs",
            "Assets/Scripts/Quillmoor.Runtime.AssemblyInfo.cs",
        ],
        false,
    );
}

#[test]
fn reads_both_path_separators() {
    derived(
        &["Tools\\X\\obj\\Debug\\a.dll", "Tools/X/obj/Debug/a.dll"],
        true,
    );
    derived(&["Assets\\obj\\Core.AssemblyInfo.cs"], false);
}
