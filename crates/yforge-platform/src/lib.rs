mod adapter;
pub mod atlassian_oauth;
mod bitbucket_cloud;
mod bitbucket_data_center;
mod checks;
mod client;
mod error;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod fake;
mod git_hosts;
mod github;
mod gitlab;
mod http;
mod jira;
mod jira_mcp;
mod jira_mcp_rpc;
#[cfg(test)]
mod jira_mcp_tests;
mod jira_service;
pub mod oauth;
mod paging;
mod service;
mod timestamp;
mod url;

pub use adapter::PrFilter;
pub use atlassian_oauth::{
    AtlassianHostedConfig, AtlassianOAuthConfig, AtlassianTokenBundle, CustomAtlassianOAuth,
};
pub use client::Client;
pub use error::{PlatformError, Result};
pub use git_hosts::{
    sign_in_options, GitHostAuth, GitHostCredential, GitHostEndpoints, GitHostRegistration,
    GitHostRegistrations,
};
pub use jira::{adf_to_plain_text, text_to_adf};
pub use jira_mcp::{
    JiraMcpAccountSummary, JiraMcpAttachment, JiraMcpCapabilities, JiraMcpComment,
    JiraMcpConnectResult, JiraMcpIssue, JiraMcpIssueDetail, JiraMcpIssueEditInput,
    JiraMcpIssueSummary, JiraMcpProject, JiraMcpRemoteLink, JiraMcpSearchResult,
    JiraMcpSiteResource, JiraMcpTransition, JiraMcpUser,
};
pub use jira_service::{jira_field_problem, NewJiraConnection};
pub use oauth::{OAuthEndpoints, OAuthRecord};
pub use service::{
    connection_field_problem, oauth_field_problem, NewConnection, NewOAuthConnection,
    PlatformService,
};
pub use url::parse_remote;
pub use yforge_core::{
    AtlassianOAuthEvent, AtlassianOAuthOptions, AtlassianOAuthStage, PlatformOAuthMethod,
    PlatformOAuthStage, PlatformSignInEvent,
};
