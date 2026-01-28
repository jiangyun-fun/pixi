use clap::Parser;
use fancy_display::FancyDisplay;
use miette::{miette, IntoDiagnostic};
use pixi_config::{Config, ConfigCli};
use pixi_core::environment::list::PackageToOutput;
use pixi_global::list::{
    collect_environments_data, get_package_records_for_environment, list_all_global_environments,
    list_specific_global_environment, print_json_environments, print_json_environment_details,
    print_toml_environments, print_toml_environment_details,
};
use pixi_global::{EnvironmentName, Project};
use std::str::FromStr;

/// Lists global environments with their dependencies and exposed commands. Can also display all packages within a specific global environment when using the --environment flag.
///
/// All environments:
///
/// - Yellow: the binaries that are exposed.
/// - Green: the packages that are explicit dependencies of the environment.
/// - Blue: the version of the installed package.
/// - Cyan: the name of the environment.
///
/// Per environment:
///
/// - Green: packages that are explicitly installed.
#[derive(Parser, Debug)]
#[clap(verbatim_doc_comment)]
pub struct Args {
    /// List only packages matching a regular expression.
    /// Without regex syntax it acts like a `contains` filter.
    #[arg()]
    pub regex: Option<String>,

    #[clap(flatten)]
    config: ConfigCli,

    /// Allows listing all the packages installed in a specific environment, with an output similar to `pixi list`.
    #[clap(short, long)]
    environment: Option<String>,

    /// Sorting strategy for the package table of an environment
    #[arg(long, default_value = "name", value_enum, requires = "environment")]
    sort_by: GlobalSortBy,

    /// Whether to output in json format
    #[arg(long)]
    pub json: bool,

    /// Whether to output in pretty json format
    #[arg(long)]
    pub json_pretty: bool,

    /// Output in TOML format to the specified file
    #[arg(long, value_name = "PATH")]
    pub toml: Option<std::path::PathBuf>,
}

/// Sorting strategy for the package table
#[derive(clap::ValueEnum, Clone, Debug, Default, PartialEq)]
pub enum GlobalSortBy {
    Size,
    #[default]
    Name,
}

pub async fn execute(args: Args) -> miette::Result<()> {
    let config = Config::with_cli_config(&args.config);
    let project = Project::discover_or_create()
        .await?
        .with_cli_config(config.clone());

    // Check if JSON output is requested
    let json_output = args.json || args.json_pretty;
    let toml_output = args.toml.is_some();

    if let Some(environment) = args.environment {
        let env_name = EnvironmentName::from_str(environment.as_str())?;
        // Verify that the environment is in sync with the manifest and report to the user otherwise
        if !project.environment_in_sync(&env_name).await? {
            tracing::warn!(
                "The environment {} is not in sync with the manifest, to sync run\n\tpixi global sync",
                env_name.fancy_display()
            );
        }

        if json_output {
            // Get environment data for JSON output
            let env = project
                .environments()
                .get(&env_name)
                .ok_or_else(|| miette!("Environment {} not found", env_name.fancy_display()))?;

            let records = get_package_records_for_environment(&project, &env_name).await?;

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
                .collect::<Vec<_>>();

            // Filter according to the regex
            if let Some(ref regex) = args.regex {
                let regex = regex::Regex::new(regex).into_diagnostic()?;
                packages_to_output.retain(|package| regex.is_match(package.name.as_normalized()));
            }

            // Sort according to the sorting strategy
            if args.sort_by == GlobalSortBy::Size {
                packages_to_output
                    .sort_by(|a, b| a.size_bytes.unwrap_or(0).cmp(&b.size_bytes.unwrap_or(0)));
            } else {
                packages_to_output.sort_by(|a, b| a.name.cmp(&b.name));
            }

            print_json_environment_details(&env_name, packages_to_output, env, args.json_pretty)?;
        } else if toml_output {
            let toml_path = args.toml.expect("toml path is checked to be some");
            let env = project
                .environments()
                .get(&env_name)
                .ok_or_else(|| miette!("Environment {} not found", env_name.fancy_display()))?;

            let records = get_package_records_for_environment(&project, &env_name).await?;
            print_toml_environment_details(&project, &env_name, records, env, &toml_path)?;
        } else {
            list_specific_global_environment(
                &project,
                &env_name,
                args.sort_by == GlobalSortBy::Size,
                args.regex,
            )
            .await?;
        }
    } else {
        // Verify that the environments are in sync with the manifest and report to the user otherwise
        if !project.environments_in_sync().await? {
            tracing::warn!(
                "The environments are not in sync with the manifest, to sync run\n\tpixi global sync"
            );
        }

        if json_output {
            // Collect environment data for JSON output
            let environments = collect_environments_data(&project, None, None, args.regex).await?;
            print_json_environments(&project, environments, args.json_pretty)?;
        } else if toml_output {
            let toml_path = args.toml.expect("toml path is checked to be some");
            let environments = collect_environments_data(&project, None, None, args.regex).await?;
            print_toml_environments(&project, environments, &toml_path)?;
        } else {
            list_all_global_environments(&project, None, None, args.regex, true).await?;
        }
    }

    Ok(())
}
