use std::io::Write;

use fancy_display::FancyDisplay;
use indexmap::{IndexMap, IndexSet};
use itertools::Itertools;
use miette::{IntoDiagnostic, miette};
use pixi_consts::consts;
use pixi_core::environment::list::{PackageToOutput, print_package_table};
use pixi_spec::PixiSpec;
use rattler_conda_types::{PackageName, PrefixRecord, Version};
use serde::Serialize;

use super::{EnvChanges, EnvState, EnvironmentName, Mapping, Project, project::ParsedEnvironment};
use crate::common::find_package_records;

/// JSON output structures for global list command

/// JSON output for listing all global environments
#[derive(Serialize)]
pub struct GlobalEnvironmentsJson {
    /// Path to the global manifest file
    pub global_manifest_path: String,
    /// List of environments
    pub environments: Vec<GlobalEnvironmentJson>,
}

/// JSON representation of a global environment
#[derive(Serialize)]
pub struct GlobalEnvironmentJson {
    /// Name of the environment
    pub name: String,
    /// Version of the main package (if applicable)
    pub version: Option<String>,
    /// Installation state
    pub state: Option<String>,
    /// Dependencies in this environment
    pub dependencies: Vec<EnvironmentDependencyJson>,
    /// Exposed binaries
    pub exposed: Vec<ExposedBinaryJson>,
    /// Shortcuts (if any)
    pub shortcuts: Vec<String>,
    /// Channels used
    pub channels: Vec<String>,
    /// Platform (if specified)
    pub platform: Option<String>,
}

/// JSON output for listing a specific environment details
#[derive(Serialize)]
pub struct GlobalEnvironmentDetailsJson {
    /// Environment details
    pub environment: EnvironmentDetailsJson,
}

/// Detailed environment information
#[derive(Serialize)]
pub struct EnvironmentDetailsJson {
    /// Name of the environment
    pub name: String,
    /// Packages in the environment
    pub packages: Vec<PackageToOutput>,
    /// Exposed binaries
    pub exposed: Vec<ExposedBinaryJson>,
    /// Channels used
    pub channels: Vec<String>,
    /// Platform (if specified)
    pub platform: Option<String>,
}

/// Dependency information for JSON output
#[derive(Serialize)]
pub struct EnvironmentDependencyJson {
    /// Package name
    pub name: String,
    /// Version (if available)
    pub version: Option<String>,
    /// Whether this is an explicit dependency
    pub is_explicit: bool,
}

/// Exposed binary information for JSON output
#[derive(Serialize)]
pub struct ExposedBinaryJson {
    /// The exposed name
    pub exposed_name: String,
    /// The actual executable name
    pub executable_name: String,
}

/// Creating the ASCII art representation of a section.
pub fn format_asciiart_section(label: &str, content: String, last: bool, more: bool) -> String {
    let prefix = if last { " " } else { "│" };
    let symbol = if more { "├" } else { "└" };
    format!("\n{prefix}   {symbol}─ {label}: {content}")
}

pub fn format_exposed(exposed: &IndexSet<Mapping>, last: bool, more: bool) -> Option<String> {
    if exposed.is_empty() {
        Some(format_asciiart_section(
            "exposes",
            console::style("Nothing").dim().red().to_string(),
            last,
            more,
        ))
    } else {
        let formatted_exposed = exposed.iter().map(format_mapping).join(", ");
        Some(format_asciiart_section(
            "exposes",
            formatted_exposed,
            last,
            more,
        ))
    }
}

fn format_mapping(mapping: &Mapping) -> String {
    let exp = mapping.exposed_name().to_string();
    if exp == mapping.executable_relname() {
        console::style(exp).yellow().to_string()
    } else {
        format!(
            "{} -> {}",
            console::style(exp).yellow(),
            console::style(mapping.executable_relname()).yellow()
        )
    }
}

fn print_meta_info(environment: &ParsedEnvironment) -> miette::Result<()> {
    // Print exposed binaries, if binary similar to path only print once.
    let formatted_exposed = environment.exposed.iter().map(format_mapping).join(", ");
    writeln!(
        std::io::stdout(),
        "{}\n{}",
        console::style("Exposes:").bold().cyan(),
        if !formatted_exposed.is_empty() {
            formatted_exposed
        } else {
            "Nothing".to_string()
        }
    )
    .inspect_err(|e| {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
    })
    .into_diagnostic()?;

    // Print channels
    if !environment.channels().is_empty() {
        writeln!(
            std::io::stdout(),
            "{}\n{}",
            console::style("Channels:").bold().cyan(),
            environment.channels().iter().join(", ")
        )
        .inspect_err(|e| {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                std::process::exit(0);
            }
        })
        .into_diagnostic()?;
    }

    // Print platform
    if let Some(platform) = environment.platform {
        writeln!(
            std::io::stdout(),
            "{} {}",
            console::style("Platform:").bold().cyan(),
            platform
        )
        .inspect_err(|e| {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                std::process::exit(0);
            }
        })
        .into_diagnostic()?;
    }

    Ok(())
}

/// List package and binaries in global environment
pub async fn list_specific_global_environment(
    project: &Project,
    environment_name: &EnvironmentName,
    sort_by_size: bool,
    regex: Option<String>,
) -> miette::Result<()> {
    let env = project
        .environments()
        .get(environment_name)
        .ok_or_else(|| miette!("Environment {} not found", environment_name.fancy_display()))?;

    let records = find_package_records(
        &project
            .env_root
            .path()
            .join(environment_name.as_str())
            .join(consts::CONDA_META_DIR),
    )
    .await?;

    let mut packages_to_output = records
        .iter()
        .map(|record| {
            PackageToOutput::new(
                &record.repodata_record.package_record,
                env.dependencies
                    .specs
                    .contains_key(&record.repodata_record.package_record.name),
            )
        })
        .collect_vec();

    // Filter according to the regex
    if let Some(ref regex) = regex {
        let regex = regex::Regex::new(regex).into_diagnostic()?;
        packages_to_output.retain(|package| regex.is_match(package.name.as_normalized()));
    }

    let output_message = if let Some(ref regex) = regex {
        format!(
            "The {} environment has {} packages filtered by regex `{}`:",
            environment_name.fancy_display(),
            console::style(packages_to_output.len()).bold(),
            regex
        )
    } else {
        format!(
            "The {} environment has {} packages:",
            environment_name.fancy_display(),
            console::style(packages_to_output.len()).bold()
        )
    };

    // Sort according to the sorting strategy
    if sort_by_size {
        packages_to_output
            .sort_by(|a, b| a.size_bytes.unwrap_or(0).cmp(&b.size_bytes.unwrap_or(0)));
    } else {
        packages_to_output.sort_by(|a, b| a.name.cmp(&b.name));
    }
    writeln!(std::io::stdout(), "{output_message}")
        .inspect_err(|e| {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                std::process::exit(0);
            }
        })
        .into_diagnostic()?;
    print_package_table(packages_to_output).into_diagnostic()?;
    print_meta_info(env)?;

    Ok(())
}

/// List all environments in the global environment
pub async fn list_all_global_environments(
    project: &Project,
    envs: Option<Vec<EnvironmentName>>,
    envs_changes: Option<&EnvChanges>,
    regex: Option<String>,
    show_header: bool,
) -> miette::Result<()> {
    let environments = collect_environments_data(project, envs, envs_changes, regex).await?;

    // Check if we should output as JSON (determined by caller)
    if environments.is_empty() {
        writeln!(std::io::stdout(), "No global environments found.")
            .inspect_err(|e| {
                if e.kind() == std::io::ErrorKind::BrokenPipe {
                    std::process::exit(0);
                }
            })
            .into_diagnostic()?;
        return Ok(());
    }

    let header = format!(
        "Global environments as specified in '{}'",
        project.manifest.path.display()
    );
    if show_header {
        writeln!(std::io::stdout(), "{header}")
            .inspect_err(|e| {
                if e.kind() == std::io::ErrorKind::BrokenPipe {
                    std::process::exit(0);
                }
            })
            .into_diagnostic()?;
    }

    print_environments_ascii(&environments)?;

    Ok(())
}

/// Collect environment data for both JSON and ASCII output
pub async fn collect_environments_data(
    project: &Project,
    envs: Option<Vec<EnvironmentName>>,
    envs_changes: Option<&EnvChanges>,
    regex: Option<String>,
) -> miette::Result<Vec<(EnvironmentName, ParsedEnvironment, Option<String>, Vec<PrefixRecord>)>> {
    let mut project_envs = project.environments().clone();
    project_envs.sort_by(|a, _, b, _| a.to_string().cmp(&b.to_string()));

    project_envs.retain(|env_name, parsed_environment| {
        if parsed_environment.dependencies.specs.is_empty() {
            tracing::warn!(
                "Environment {} doesn't contain dependencies. Skipping.",
                env_name.fancy_display()
            );
            false
        } else {
            true
        }
    });

    if let Some(regex) = regex {
        let regex = regex::Regex::new(&regex).into_diagnostic()?;
        project_envs.retain(|env_name, _| regex.is_match(env_name.as_str()));
    }

    if let Some(envs) = envs {
        project_envs.retain(|env_name, _| envs.contains(env_name));
    }

    let mut environments = Vec::new();
    let len = project_envs.len();

    for (idx, (env_name, env)) in project_envs.iter().enumerate() {
        let env_dir = project.env_root.path().join(env_name.as_str());
        let conda_meta = env_dir.join(consts::CONDA_META_DIR);
        let records = find_package_records(&conda_meta).await?;

        let _last = (idx + 1) == len;

        // get the state of the environment if available
        // and also it's state if present
        let state = envs_changes
            .and_then(|env_changes| env_changes.changes.get(env_name))
            .map(|state| match state {
                EnvState::Installed => {
                    format!("({})", console::style("installed".to_string()).green())
                }
                EnvState::NotChanged(reason) => {
                    format!("({})", reason.fancy_display())
                }
            });

        environments.push((env_name.clone(), env.clone(), state, records));
    }

    Ok(environments)
}

/// Print environments in ASCII format
fn print_environments_ascii(
    environments: &[(EnvironmentName, ParsedEnvironment, Option<String>, Vec<PrefixRecord>)],
) -> miette::Result<()> {
    let mut message = String::new();
    let len = environments.len();

    for (idx, (env_name, env, state, records)) in environments.iter().enumerate() {
        let last = (idx + 1) == len;

        if last {
            message.push_str("└──");
        } else {
            message.push_str("├──");
        }

        if !env
            .dependencies
            .specs
            .iter()
            .any(|(pkg_name, _spec)| pkg_name.as_normalized() != env_name.as_str())
        {
            if let Some(env_package) = records.iter().find(|rec| {
                rec.repodata_record.package_record.name.as_normalized() == env_name.as_str()
            }) {
                // output the environment name and version
                message.push_str(&format!(
                    " {}: {} {}",
                    env_name.fancy_display(),
                    console::style(env_package.repodata_record.package_record.version.clone())
                        .blue(),
                    state.as_ref().unwrap_or(&String::new())
                ));
            } else {
                message.push_str(&format!(" {} {}", env_name.fancy_display(),
                    state.as_ref().unwrap_or(&String::new())));
            }
        } else {
            message.push_str(&format!(" {} {}", env_name.fancy_display(),
                state.as_ref().unwrap_or(&String::new())));
        }

        // Write dependencies
        if let Some(dep_message) = format_dependencies(
            env_name.as_str(),
            &env.dependencies.specs,
            &records,
            last,
            !env.exposed.is_empty(),
        ) {
            message.push_str(&dep_message);
        }

        // Check for shortcuts
        let shortcuts = env.shortcuts.clone().unwrap_or_else(IndexSet::new);

        // Write exposed binaries
        if let Some(exp_message) = format_exposed(&env.exposed, last, !shortcuts.is_empty()) {
            message.push_str(&exp_message);
        }

        // Write shortcuts
        if !shortcuts.is_empty() {
            message.push_str(&format_asciiart_section(
                "shortcuts",
                shortcuts.iter().map(PackageName::as_normalized).join(", "),
                last,
                false,
            ));
        }

        if !last {
            message.push('\n');
        }
    }

    writeln!(std::io::stdout(), "{message}")
        .inspect_err(|e| {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                std::process::exit(0);
            }
        })
        .into_diagnostic()?;

    Ok(())
}

/// Display a dependency in a human-readable format.
fn display_dependency(name: &PackageName, version: Option<Version>) -> String {
    if let Some(version) = version {
        format!(
            "{} {}",
            console::style(name.as_normalized()).green(),
            console::style(version).blue()
        )
    } else {
        console::style(name.as_normalized()).green().to_string()
    }
}

fn format_dependencies(
    env_name: &str,
    dependencies: &IndexMap<PackageName, PixiSpec>,
    records: &[PrefixRecord],
    last: bool,
    more: bool,
) -> Option<String> {
    if dependencies
        .iter()
        .any(|(pkg_name, _spec)| pkg_name.as_normalized() != env_name)
    {
        let content = dependencies
            .iter()
            .map(|(name, _spec)| {
                let version = records
                    .iter()
                    .find(|rec| {
                        rec.repodata_record.package_record.name.as_normalized()
                            == name.as_normalized()
                    })
                    .map(|rec| rec.repodata_record.package_record.version.version().clone());
                display_dependency(name, version)
            })
            .join(", ");
        Some(format_asciiart_section("dependencies", content, last, more))
    } else {
        None
    }
}

/// Print JSON output for all global environments
pub fn print_json_environments(
    project: &Project,
    environments: Vec<(EnvironmentName, ParsedEnvironment, Option<String>, Vec<PrefixRecord>)>,
    json_pretty: bool,
) -> miette::Result<()> {
    let json_envs: Vec<GlobalEnvironmentJson> = environments
        .into_iter()
        .map(|(env_name, env, state, records)| {
            // Convert dependencies
            let dependencies = env
                .dependencies
                .specs
                .iter()
                .map(|(name, _spec)| {
                    let version = records
                        .iter()
                        .find(|rec| {
                            rec.repodata_record.package_record.name.as_normalized() == name.as_normalized()
                        })
                        .map(|rec| rec.repodata_record.package_record.version.version().clone());

                    EnvironmentDependencyJson {
                        name: name.as_normalized().to_string(),
                        version: version.map(|v| v.to_string()),
                        is_explicit: true,
                    }
                })
                .collect();

            // Convert exposed binaries
            let exposed = env
                .exposed
                .iter()
                .map(|mapping| ExposedBinaryJson {
                    exposed_name: mapping.exposed_name().to_string(),
                    executable_name: mapping.executable_name().to_string(),
                })
                .collect();

            // Convert shortcuts
            let shortcuts = env
                .shortcuts
                .as_ref()
                .map_or_else(Vec::new, |s| s.iter().map(|p| p.as_normalized().to_string()).collect());

            // Convert channels
            let channels = env
                .channels
                .iter()
                .map(|c| c.channel.to_string())
                .collect();

            // Get the version from records if available
            let version = records
                .iter()
                .find(|rec| {
                    rec.repodata_record.package_record.name.as_normalized() == env_name.as_str()
                })
                .map(|rec| rec.repodata_record.package_record.version.version().to_string());

            GlobalEnvironmentJson {
                name: env_name.as_str().to_string(),
                version,
                state,
                dependencies,
                exposed,
                shortcuts,
                channels,
                platform: env.platform.map(|p| p.to_string()),
            }
        })
        .collect();

    let json_output = GlobalEnvironmentsJson {
        global_manifest_path: project.manifest.path.display().to_string(),
        environments: json_envs,
    };

    let json_string = if json_pretty {
        serde_json::to_string_pretty(&json_output).into_diagnostic()?
    } else {
        serde_json::to_string(&json_output).into_diagnostic()?
    };

    writeln!(std::io::stdout(), "{json_string}")
        .inspect_err(|e| {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                std::process::exit(0);
            }
        })
        .into_diagnostic()?;

    Ok(())
}

/// Get package records for a specific environment (public helper for CLI)
pub async fn get_package_records_for_environment(
    project: &Project,
    environment_name: &EnvironmentName,
) -> miette::Result<Vec<PrefixRecord>> {
    find_package_records(
        &project
            .env_root
            .path()
            .join(environment_name.as_str())
            .join(consts::CONDA_META_DIR),
    )
    .await
}

/// Print JSON output for a specific environment details
pub fn print_json_environment_details(
    environment_name: &EnvironmentName,
    packages: Vec<PackageToOutput>,
    env: &ParsedEnvironment,
    json_pretty: bool,
) -> miette::Result<()> {
    // Convert exposed binaries
    let exposed = env
        .exposed
        .iter()
        .map(|mapping| ExposedBinaryJson {
            exposed_name: mapping.exposed_name().to_string(),
            executable_name: mapping.executable_name().to_string(),
        })
        .collect();

    // Convert channels
    let channels = env
        .channels
        .iter()
        .map(|c| c.channel.to_string())
        .collect();

    let json_output = GlobalEnvironmentDetailsJson {
        environment: EnvironmentDetailsJson {
            name: environment_name.as_str().to_string(),
            packages,
            exposed,
            channels,
            platform: env.platform.map(|p| p.to_string()),
        },
    };

    let json_string = if json_pretty {
        serde_json::to_string_pretty(&json_output).into_diagnostic()?
    } else {
        serde_json::to_string(&json_output).into_diagnostic()?
    };

    writeln!(std::io::stdout(), "{json_string}")
        .inspect_err(|e| {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                std::process::exit(0);
            }
        })
        .into_diagnostic()?;

    Ok(())
}

/// Print TOML output for all global environments
pub fn print_toml_environments(
    _project: &Project,
    environments: Vec<(EnvironmentName, ParsedEnvironment, Option<String>, Vec<PrefixRecord>)>,
    toml_path: &std::path::Path,
) -> miette::Result<()> {
    let mut toml_output = String::from("version = 1\n\n");

    // Sort environments by name for consistent output
    let mut sorted_environments = environments;
    sorted_environments.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));

    for (env_name, env, _state, records) in sorted_environments {
        toml_output.push_str(&format!("[envs.{}]\n", env_name.as_str()));

        // Add channels
        toml_output.push_str("channels = [");
        let channels: Vec<String> = env.channels.iter().map(|c| format!("\"{}\"", c.channel)).collect();
        toml_output.push_str(&channels.join(", "));
        toml_output.push_str("]\n");

        // Add dependencies with exact versions
        toml_output.push_str("[envs.");
        toml_output.push_str(env_name.as_str());
        toml_output.push_str(".dependencies]\n");

        for (name, _spec) in env.dependencies.specs.iter() {
            let pkg_name = name.as_normalized();
            let version = records
                .iter()
                .find(|rec| {
                    rec.repodata_record.package_record.name.as_normalized() == pkg_name
                })
                .map(|rec| {
                    format!(
                        "=={}",
                        rec.repodata_record.package_record.version.version()
                    )
                });

            if let Some(v) = version {
                // Check if package name needs quoting (contains dots or dashes)
                if pkg_name.contains('.') || pkg_name.contains('-') {
                    toml_output.push_str(&format!("\"{}\" = \"{}\"\n", pkg_name, v));
                } else {
                    toml_output.push_str(&format!("{} = \"{}\"\n", pkg_name, v));
                }
            }
        }

        // Add exposed binaries
        if !env.exposed.is_empty() {
            toml_output.push_str("[envs.");
            toml_output.push_str(env_name.as_str());
            toml_output.push_str(".exposed]\n");
            for mapping in env.exposed.iter() {
                let exposed_name = mapping.exposed_name().to_string();
                // Quote exposed names that contain dots (e.g., "bwa-mem2.avx")
                if exposed_name.contains('.') {
                    toml_output.push_str(&format!(
                        "\"{}\" = \"{}\"\n",
                        exposed_name,
                        mapping.executable_relname()
                    ));
                } else {
                    toml_output.push_str(&format!(
                        "{} = \"{}\"\n",
                        exposed_name,
                        mapping.executable_relname()
                    ));
                }
            }
        }

        // Add platform if specified
        if let Some(platform) = env.platform {
            toml_output.push_str(&format!("platform = \"{}\"\n", platform));
        }

        toml_output.push('\n');
    }

    std::fs::write(toml_path, toml_output)
        .into_diagnostic()?;

    // Notify user
    writeln!(
        std::io::stdout(),
        "TOML manifest written to '{}'",
        toml_path.display()
    )
    .inspect_err(|e| {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
    })
    .into_diagnostic()?;

    Ok(())
}

/// Print TOML output for a specific environment details
pub fn print_toml_environment_details(
    _project: &Project,
    environment_name: &EnvironmentName,
    records: Vec<PrefixRecord>,
    env: &ParsedEnvironment,
    toml_path: &std::path::Path,
) -> miette::Result<()> {
    let mut toml_output = String::from("version = 1\n\n");

    toml_output.push_str(&format!("[envs.{}]\n", environment_name.as_str()));

    // Add channels
    toml_output.push_str("channels = [");
    let channels: Vec<String> = env.channels.iter().map(|c| format!("\"{}\"", c.channel)).collect();
    toml_output.push_str(&channels.join(", "));
    toml_output.push_str("]\n");

    // Add all packages with exact versions
    toml_output.push_str("[envs.");
    toml_output.push_str(environment_name.as_str());
    toml_output.push_str(".dependencies]\n");

    for record in records.iter() {
        let pkg_name = record.repodata_record.package_record.name.as_normalized();
        let version = format!(
            "=={}",
            record.repodata_record.package_record.version.version()
        );

        // Check if package name needs quoting (contains dots or dashes)
        if pkg_name.contains('.') || pkg_name.contains('-') {
            toml_output.push_str(&format!("\"{}\" = \"{}\"\n", pkg_name, version));
        } else {
            toml_output.push_str(&format!("{} = \"{}\"\n", pkg_name, version));
        }
    }

    // Add exposed binaries
    if !env.exposed.is_empty() {
        toml_output.push_str("[envs.");
        toml_output.push_str(environment_name.as_str());
        toml_output.push_str(".exposed]\n");
        for mapping in env.exposed.iter() {
            let exposed_name = mapping.exposed_name().to_string();
            // Quote exposed names that contain dots (e.g., "bwa-mem2.avx")
            if exposed_name.contains('.') {
                toml_output.push_str(&format!(
                    "\"{}\" = \"{}\"\n",
                    exposed_name,
                    mapping.executable_relname()
                ));
            } else {
                toml_output.push_str(&format!(
                    "{} = \"{}\"\n",
                    exposed_name,
                    mapping.executable_relname()
                ));
            }
        }
    }

    // Add platform if specified
    if let Some(platform) = env.platform {
        toml_output.push_str(&format!("platform = \"{}\"\n", platform));
    }

    std::fs::write(toml_path, toml_output)
        .into_diagnostic()?;

    // Notify user
    writeln!(
        std::io::stdout(),
        "TOML manifest written to '{}'",
        toml_path.display()
    )
    .inspect_err(|e| {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
    })
    .into_diagnostic()?;

    Ok(())
}
