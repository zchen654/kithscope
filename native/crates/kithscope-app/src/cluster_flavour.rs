//! A context's Kubernetes flavour (EKS, AKS, GKE, ACK, …) for its badge, read
//! from the kubeconfig without connecting: the API server's host, the
//! credential plugin's command and well-known context names. After a connection
//! the server's version string can name it too (ACK and on-premises clusters
//! often have no other sign).
use kithscope_kube::ContextChoice;

/// A flavour's key (for its tint) and its badge text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Flavour {
    pub key: &'static str,
    pub badge: &'static str,
}
const fn flavour(key: &'static str, badge: &'static str) -> Flavour {
    Flavour { key, badge }
}
pub(crate) const EKS: Flavour = flavour("eks", "EKS");
pub(crate) const AKS: Flavour = flavour("aks", "AKS");
pub(crate) const GKE: Flavour = flavour("gke", "GKE");
pub(crate) const ACK: Flavour = flavour("ack", "ACK");
pub(crate) const TKE: Flavour = flavour("tke", "TKE");
pub(crate) const DOKS: Flavour = flavour("doks", "DO");
pub(crate) const LKE: Flavour = flavour("lke", "LKE");
pub(crate) const OKE: Flavour = flavour("oke", "OKE");
pub(crate) const OPENSHIFT: Flavour = flavour("openshift", "OCP");
pub(crate) const KIND: Flavour = flavour("local", "kind");
pub(crate) const K3D: Flavour = flavour("local", "k3d");
pub(crate) const MINIKUBE: Flavour = flavour("local", "mini");
pub(crate) const DESKTOP: Flavour = flavour("local", "DD");
pub(crate) const RANCHER_DESKTOP: Flavour = flavour("local", "RD");
pub(crate) const ORBSTACK: Flavour = flavour("local", "Orb");

/// Every flavour by key, for a value saved after a connection.
pub(crate) fn by_badge(badge: &str) -> Option<Flavour> {
    if badge == "DOKS" {
        return Some(DOKS);
    }
    [
        EKS,
        AKS,
        GKE,
        ACK,
        TKE,
        DOKS,
        LKE,
        OKE,
        OPENSHIFT,
        KIND,
        K3D,
        MINIKUBE,
        DESKTOP,
        RANCHER_DESKTOP,
        ORBSTACK,
    ]
    .into_iter()
    .find(|f| f.badge == badge)
}

/// The flavour a kubeconfig context shows before connecting, when it is clear.
pub(crate) fn detect(choice: &ContextChoice) -> Option<Flavour> {
    let host = choice
        .server
        .as_deref()
        .map(|s| {
            s.rsplit_once(':')
                .map_or(s, |(h, _)| h)
                .to_ascii_lowercase()
        })
        .unwrap_or_default();
    let exec = choice.exec.as_deref().unwrap_or("");
    let command = exec.split(' ').next().unwrap_or("");
    let name = choice.name.as_str();
    let ends = |suffix: &str| host.ends_with(suffix);
    if ends(".eks.amazonaws.com")
        || ends(".eks.amazonaws.com.cn")
        || name.starts_with("arn:aws:eks:")
        || name.starts_with("arn:aws-cn:eks:")
        || command == "aws-iam-authenticator"
        || (command == "aws" && exec.contains("eks"))
    {
        return Some(EKS);
    }
    if ends(".azmk8s.io") || command == "kubelogin" && !exec.contains("oidc") {
        return Some(AKS);
    }
    if command == "gke-gcloud-auth-plugin" || name.starts_with("gke_") {
        return Some(GKE);
    }
    if command == "ack-ram-tool" || command == "ack-ram-authenticator" || ends(".aliyuncs.com") {
        return Some(ACK);
    }
    // TKE: its CAM plugin, or a console context named after the cluster id.
    if command == "tke-cam-tool" || name.starts_with("cls-") {
        return Some(TKE);
    }
    if ends(".k8s.ondigitalocean.com") || name.starts_with("do-") && command == "doctl" {
        return Some(DOKS);
    }
    if ends(".linodelke.net") {
        return Some(LKE);
    }
    if ends(".oraclecloud.com") || command == "oci" {
        return Some(OKE);
    }
    if name.starts_with("kind-") {
        return Some(KIND);
    }
    if name.starts_with("k3d-") {
        return Some(K3D);
    }
    match name {
        "minikube" => Some(MINIKUBE),
        "docker-desktop" | "docker-for-desktop" => Some(DESKTOP),
        "rancher-desktop" => Some(RANCHER_DESKTOP),
        "orbstack" => Some(ORBSTACK),
        _ => None,
    }
}

/// The flavour a connected server's `gitVersion` names (as "v1.30.1-aliyun.1").
pub(crate) fn from_version(git_version: &str) -> Option<Flavour> {
    let v = git_version.to_ascii_lowercase();
    if v.contains("-eks-") {
        Some(EKS)
    } else if v.contains("-gke.") {
        Some(GKE)
    } else if v.contains("aliyun") {
        Some(ACK)
    } else if v.contains("-tke.") {
        Some(TKE)
    } else if v.contains("+k3s") {
        Some(K3D)
    } else {
        None
    }
}

/// An EKS ARN context's cluster name, region and account:
/// `arn:aws:eks:ap-southeast-1:0848…:cluster/prod` → ("prod", "ap-southeast-1", "0848…").
pub(crate) fn eks_arn(context: &str) -> Option<(&str, &str, &str)> {
    let rest = context
        .strip_prefix("arn:aws:eks:")
        .or_else(|| context.strip_prefix("arn:aws-cn:eks:"))
        .or_else(|| context.strip_prefix("arn:aws-us-gov:eks:"))?;
    let mut parts = rest.splitn(3, ':');
    let (region, account, resource) = (parts.next()?, parts.next()?, parts.next()?);
    let cluster = resource.strip_prefix("cluster/")?;
    (!cluster.is_empty()).then_some((cluster, region, account))
}

/// The name a context shows when the user has not named it: an EKS ARN's
/// cluster, a GKE `gke_project_zone_cluster` context's cluster, else itself.
pub(crate) fn default_name(context: &str) -> String {
    if let Some((cluster, ..)) = eks_arn(context) {
        return cluster.to_owned();
    }
    if let Some(rest) = context.strip_prefix("gke_") {
        let parts: Vec<_> = rest.splitn(3, '_').collect();
        if parts.len() == 3 && !parts[2].is_empty() {
            return parts[2].to_owned();
        }
    }
    context.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn choice(name: &str, server: Option<&str>, exec: Option<&str>) -> ContextChoice {
        ContextChoice {
            name: name.into(),
            server: server.map(Into::into),
            exec: exec.map(Into::into),
            ..ContextChoice::default()
        }
    }
    #[test]
    fn kubeconfig_signs_name_the_flavour() {
        let cases = [
            (
                choice("a", Some("ABC.gr7.ap-southeast-1.eks.amazonaws.com"), None),
                Some(EKS),
            ),
            (
                choice("arn:aws:eks:us-east-1:1:cluster/x", None, None),
                Some(EKS),
            ),
            (choice("b", None, Some("aws eks get-token")), Some(EKS)),
            (
                choice("c", Some("dev-abc.hcp.westeurope.azmk8s.io:443"), None),
                Some(AKS),
            ),
            (choice("c2", None, Some("kubelogin get-token")), Some(AKS)),
            (choice("gke_p_z_c", None, None), Some(GKE)),
            (choice("d", None, Some("gke-gcloud-auth-plugin")), Some(GKE)),
            (
                choice("e", None, Some("ack-ram-tool credential-plugin get-token")),
                Some(ACK),
            ),
            (
                choice("kind-alpha", Some("127.0.0.1:52811"), None),
                Some(KIND),
            ),
            (choice("docker-desktop", None, None), Some(DESKTOP)),
            (
                choice("f", None, Some("tke-cam-tool exec-cred token")),
                Some(TKE),
            ),
            (
                choice("cls-8xk2m4qa-context-default", None, None),
                Some(TKE),
            ),
            (choice("staging", Some("10.0.0.1:6443"), None), None),
            (choice("oidc", None, Some("kubectl oidc-login")), None),
        ];
        for (choice, expected) in cases {
            assert_eq!(detect(&choice), expected, "{choice:?}");
        }
    }
    #[test]
    fn versions_and_names_are_read_as_expected() {
        assert_eq!(from_version("v1.30.1-aliyun.1"), Some(ACK));
        assert_eq!(from_version("v1.31.2-eks-7f9249a"), Some(EKS));
        assert_eq!(from_version("v1.30.5-gke.1014001"), Some(GKE));
        assert_eq!(from_version("v1.30.0-tke.6"), Some(TKE));
        assert_eq!(from_version("v1.32.0"), None);
        assert_eq!(
            eks_arn("arn:aws:eks:ap-southeast-1:084828572383:cluster/cag-lz"),
            Some(("cag-lz", "ap-southeast-1", "084828572383"))
        );
        assert_eq!(
            default_name("arn:aws:eks:ap-southeast-1:1:cluster/prod"),
            "prod"
        );
        assert_eq!(default_name("gke_analytics_europe-west1_main"), "main");
        assert_eq!(default_name("payments-ack"), "payments-ack");
        assert_eq!(by_badge("ACK"), Some(ACK));
        assert_eq!(by_badge("TKE"), Some(TKE));
    }
}
