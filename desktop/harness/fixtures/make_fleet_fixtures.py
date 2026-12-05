"""Writes the fleet fixtures: aws_ec2 (aws/AKIAEC2*, aws/ASIAEC2*), gcp_compute_engine
(gcp/harness-fleet-*, gcp/harness-org-*, gcp/resourcemanager/) and jamf_pro (jamf/).

Every VM and Mac here is made up. Each payload is the collector's frame -- `arthur1.`
then base64 of the gzipped evidence rows -- built from the synthetic rows in local/, so
the agents found match what the local scenario finds on the same rows.

    python3 -I make_fleet_fixtures.py     # from this folder; rewrites the files above
"""

import base64
import gzip
import hashlib
import json
import os
import shutil
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
LINUX_ROWS = json.load(open(os.path.join(HERE, "local/workstation/inventory.json")))
MAC_ROWS = json.load(open(os.path.join(HERE, "local/mac/inventory.json")))
# No scan rows: dated by the MDM's report date instead.
UNDATED_MAC_ROWS = [r for r in MAC_ROWS if r["kind"] != "scan"]
SMALL_ROWS = [r for r in LINUX_ROWS if r["kind"] == "scan" or "goose" in r["id"]]

RECENT = "2026-11-30T10:00:00Z"
STALE = "2020-01-01T00:00:00Z"


def frame(rows):
    raw = json.dumps(rows, separators=(",", ":")).encode()
    return "arthur1." + base64.b64encode(gzip.compress(raw, mtime=0)).decode()


def status(when, failed=False):
    tail = " failed=1 osquery=absent" if failed else ""
    return f"ok last={when} rows=22 next=timer{tail}"


def write(path, body):
    path = os.path.join(HERE, path)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        json.dump(body, f, indent=1)
        f.write("\n")


def pages(*bodies):
    return {"pages": list(bodies)}


def error(status_code, code, message):
    return {"error": {"status": status_code, "code": code, "message": message}}


# --- aws_ec2 -----------------------------------------------------------------------


def entries(values, split=None):
    """SSM custom inventory entries for `{key: value}`, each value one part, or two."""
    out = []
    for key, value in values.items():
        sha = hashlib.sha256(value.encode()).hexdigest()
        cut = [value] if split != key else [value[: len(value) // 2], value[len(value) // 2 :]]
        for i, piece in enumerate(cut, 1):
            out.append({"Key": key, "Part": str(i), "Parts": str(len(cut)), "Sha256": sha, "Value": piece})
    return out


def inventory(instance, *entry_pages):
    return pages(
        *[
            {
                "TypeName": "Custom:ArthurAIDiscovery",
                "InstanceId": instance,
                "SchemaVersion": "1.0",
                "CaptureTime": "2026-11-30T10:05:00Z",
                "Entries": page,
            }
            for page in entry_pages
        ]
    )


def instance(iid, state, tags=(), windows=False):
    body = {
        "instanceId": iid,
        "imageId": "ami-00000000000000000",
        "instanceState": {"code": 16 if state == "running" else 80, "name": state},
        "instanceType": "t3.small",
    }
    if windows:
        body["platform"] = "windows"
    if tags:
        body["tagSet"] = [{"key": k, "value": v} for k, v in tags]
    return body


def reservation(owner, *instances):
    return {"reservationId": "r-0" + owner[:8], "ownerId": owner, "instancesSet": list(instances)}


def managed(*ids):
    return {"InstanceInformationList": [{"InstanceId": i, "PingStatus": "Online", "ResourceType": "EC2Instance"} for i in ids]}


def regions(*names):
    return pages({"regionInfo": [{"regionName": n, "regionEndpoint": f"ec2.{n}.amazonaws.com", "optInStatus": "opt-in-not-required"} for n in names]})


def ec2():
    for d in os.listdir(os.path.join(HERE, "aws")):
        if d.startswith(("AKIAEC2", "ASIAEC2")):
            shutil.rmtree(os.path.join(HERE, "aws", d))
    ok_linux = {"inventory": frame(LINUX_ROWS), "status": status(RECENT)}
    ok_small = {"inventory": frame(SMALL_ROWS), "status": status(RECENT, failed=True)}

    # One account, two regions, every way an instance can go.
    fleet, own = "aws/AKIAEC2FLEET0000001", "111111111111"
    east = f"{fleet}/us-east-1"
    write(f"{east}/DescribeInstanceInformation.json", pages(
        managed("i-0a000000000000001", "i-0a000000000000002", "i-0a000000000000005", "i-0a000000000000006"),
        managed(*[f"i-0a0000000000000{n:02d}" for n in range(7, 14)]),
    ))
    write(f"{east}/DescribeInstances.json", pages(
        {"reservationSet": [reservation(own,
            instance("i-0a000000000000001", "running", [("Name", "build-01"), ("env", "prod")]),
            instance("i-0a000000000000002", "running", [("Name", "win-01")], windows=True),
            instance("i-0a000000000000003", "running", [("Name", "unmanaged-01")]),
            instance("i-0a000000000000004", "stopped", [("Name", "old-box"), ("env", "prod")]),
        )]},
        {"reservationSet": [reservation(own,
            instance("i-0a000000000000005", "running", [("Name", "split-parts")]),
            instance("i-0a000000000000006", "running", [("Name", "sandbox-01"), ("env", "sandbox")]),
            instance("i-0a000000000000007", "running", [("Name", "no-inventory")]),
            instance("i-0a000000000000008", "running", [("Name", "stale-01")]),
            instance("i-0a000000000000009", "pending", [("Name", "missing-part")]),
        ), reservation(own,
            instance("i-0a000000000000010", "running", [("Name", "gone-from-ssm")]),
            instance("i-0a000000000000011", "running", [("Name", "refused-read")]),
            instance("i-0a000000000000012", "running", [("Name", "no-cache")]),
            instance("i-0a000000000000013", "running", [("Name", "garbled")]),
        )]},
    ))
    write(f"{east}/ListInventoryEntries.i-0a000000000000001.json", inventory("i-0a000000000000001", entries(ok_linux)))
    write(f"{east}/ListInventoryEntries.i-0a000000000000004.json", inventory("i-0a000000000000004", entries(ok_small)))
    split = entries(ok_small, split="inventory")
    write(f"{east}/ListInventoryEntries.i-0a000000000000005.json", inventory("i-0a000000000000005", split[:1], split[1:]))
    write(f"{east}/ListInventoryEntries.i-0a000000000000007.json", error(400, "InvalidTypeNameException", "The type name Custom:ArthurAIDiscovery is not valid."))
    write(f"{east}/ListInventoryEntries.i-0a000000000000008.json", inventory("i-0a000000000000008", entries({"inventory": frame(SMALL_ROWS), "status": status(STALE)})))
    write(f"{east}/ListInventoryEntries.i-0a000000000000009.json", inventory("i-0a000000000000009", entries(ok_small, split="inventory")[1:]))
    write(f"{east}/ListInventoryEntries.i-0a000000000000010.json", error(400, "InvalidInstanceId", "Instance i-0a000000000000010 is not managed by Systems Manager."))
    write(f"{east}/ListInventoryEntries.i-0a000000000000011.json", error(400, "ValidationException", "1 validation error detected."))
    write(f"{east}/ListInventoryEntries.i-0a000000000000012.json", inventory("i-0a000000000000012", entries({"inventory": "no-cache", "status": status(RECENT)})))
    write(f"{east}/ListInventoryEntries.i-0a000000000000013.json", inventory("i-0a000000000000013", entries({"inventory": "arthur1.!!not-base64!!", "status": status(RECENT)})))
    west = f"{fleet}/us-west-2"
    write(f"{west}/DescribeInstanceInformation.json", pages(managed()))
    write(f"{west}/DescribeInstances.json", pages({"reservationSet": [reservation(own,
        instance("i-0b000000000000001", "running", [("Name", "west-unmanaged")]))]}))

    # An organization: one member read, one refusing the role, one refusing SSM in a
    # region and not having enabled another, one suspended (not listed for a scan).
    org = "aws/AKIAEC2ORG000000001"
    write(f"{org}/us-east-1/ListAccounts.json", pages(
        {"Accounts": [
            {"Id": "222222222222", "Arn": "arn:aws:organizations::111111111111:account/o-harness/222222222222", "Name": "member-a", "Email": "member-a@example.com", "Status": "ACTIVE", "JoinedMethod": "CREATED", "JoinedTimestamp": 1700000000},
            {"Id": "333333333333", "Arn": "arn:aws:organizations::111111111111:account/o-harness/333333333333", "Name": "member-b", "Email": "member-b@example.com", "Status": "ACTIVE", "JoinedMethod": "INVITED", "JoinedTimestamp": 1700000000},
        ]},
        {"Accounts": [
            {"Id": "444444444444", "Arn": "arn:aws:organizations::111111111111:account/o-harness/444444444444", "Name": "member-c", "Email": "member-c@example.com", "Status": "SUSPENDED", "JoinedMethod": "CREATED", "JoinedTimestamp": 1700000000},
            {"Id": "555555555555", "Arn": "arn:aws:organizations::111111111111:account/o-harness/555555555555", "Name": "member-d", "Email": "member-d@example.com", "Status": "ACTIVE", "JoinedMethod": "CREATED", "JoinedTimestamp": 1700000000},
        ]},
    ))
    write(f"{org}/AssumeRole.222222222222.json", pages({"AccessKeyId": "ASIAEC2MEMBER0000222"}))
    write(f"{org}/AssumeRole.333333333333.json", error(403, "AccessDenied", "User: arn:aws:iam::111111111111:user/deckard-scanner is not authorized to perform: sts:AssumeRole on resource: arn:aws:iam::333333333333:role/arthur-ai-discovery"))
    write(f"{org}/AssumeRole.555555555555.json", pages({"AccessKeyId": "ASIAEC2MEMBER0000555"}))
    a = "aws/ASIAEC2MEMBER0000222"
    write(f"{a}/us-east-1/DescribeRegions.json", regions("us-east-1", "us-west-2"))
    write(f"{a}/us-east-1/DescribeInstanceInformation.json", pages(managed("i-0c000000000000001")))
    write(f"{a}/us-east-1/DescribeInstances.json", pages({"reservationSet": [reservation("222222222222",
        instance("i-0c000000000000001", "running", [("Name", "member-a-01")]))]}))
    write(f"{a}/us-east-1/ListInventoryEntries.i-0c000000000000001.json", inventory("i-0c000000000000001", entries(ok_linux)))
    d = "aws/ASIAEC2MEMBER0000555"
    write(f"{d}/us-east-1/DescribeRegions.json", regions("eu-west-1", "us-east-1"))
    write(f"{d}/us-east-1/DescribeInstanceInformation.json", error(400, "AccessDeniedException", "User: arn:aws:sts::555555555555:assumed-role/arthur-ai-discovery/arthur-ai-discovery is not authorized to perform: ssm:DescribeInstanceInformation"))
    write(f"{d}/eu-west-1/DescribeInstanceInformation.json", pages(managed("i-0d000000000000001")))
    write(f"{d}/eu-west-1/DescribeInstances.json", pages({"reservationSet": [reservation("555555555555",
        instance("i-0d000000000000001", "running", [("Name", "member-d-eu")]))]}))
    write(f"{d}/eu-west-1/ListInventoryEntries.i-0d000000000000001.json", inventory("i-0d000000000000001", entries(ok_small)))

    # A key AWS does not know.
    write("aws/AKIAEC2BADKEY0000001/us-east-1/DescribeInstanceInformation.json", error(400, "UnrecognizedClientException", "The security token included in the request is invalid."))
    # Every account refused: the scan fails rather than reading as an empty fleet.
    write("aws/AKIAEC2REFUSED000001/AssumeRole.666666666666.json", error(403, "AccessDenied", "User: arn:aws:iam::111111111111:user/deckard-scanner is not authorized to perform: sts:AssumeRole"))


# --- gcp_compute_engine --------------------------------------------------------------


def g_error(code, reason, message):
    status = {400: "INVALID_ARGUMENT", 403: "PERMISSION_DENIED", 404: "NOT_FOUND"}[code]
    return {"error": {"status": code, "body": {"error": {"code": code, "message": message, "errors": [{"message": message, "domain": "global", "reason": reason}], "status": status}}}}


def vm(project, zone, vid, name, status_, labels=None, guest=None, osconfig=None):
    items = []
    if guest is not None:
        items.append({"key": "enable-guest-attributes", "value": guest})
    if osconfig is not None:
        items.append({"key": "enable-osconfig", "value": osconfig})
    items.append({"key": "startup-script", "value": "#!/bin/sh\necho never read\n"})
    body = {
        "kind": "compute#instance",
        "id": vid,
        "name": name,
        "status": status_,
        "zone": f"https://www.googleapis.com/compute/v1/projects/{project}/zones/{zone}",
        "machineType": f"https://www.googleapis.com/compute/v1/projects/{project}/zones/{zone}/machineTypes/e2-small",
        "metadata": {"kind": "compute#metadata", "fingerprint": "AAAAAAAAAAA=", "items": items},
    }
    if labels:
        body["labels"] = labels
    return body


def guest(values):
    return pages({
        "kind": "compute#guestAttributes",
        "queryPath": "arthur/",
        "queryValue": {"items": [{"namespace": "arthur", "key": k, "value": v} for k, v in values.items()]},
    })


def zones(**by_zone):
    return {"kind": "compute#instanceAggregatedList", "items": {
        f"zones/{z.replace('_', '-')}": ({"instances": vms} if vms else {"warning": {"code": "NO_RESULTS_ON_PAGE", "message": "There are no results for scope."}})
        for z, vms in by_zone.items()
    }}


def project_meta(guest_flag, osconfig_flag):
    return pages({"kind": "compute#project", "name": "p", "commonInstanceMetadata": {"items": [
        {"key": "enable-guest-attributes", "value": guest_flag},
        {"key": "enable-osconfig", "value": osconfig_flag},
        {"key": "ssh-keys", "value": "never read"},
    ]}})


def gce():
    for d in os.listdir(os.path.join(HERE, "gcp")):
        if d.startswith(("harness-fleet-", "harness-org-")) or d == "resourcemanager":
            shutil.rmtree(os.path.join(HERE, "gcp", d))
    ok_linux = {"inventory": frame(LINUX_ROWS), "status": status(RECENT)}
    ok_small = {"inventory": frame(SMALL_ROWS), "status": status(RECENT, failed=True)}
    a = "gcp/harness-fleet-a"
    za, zb = "us-central1-a", "europe-west4-b"
    write(f"{a}/compute.aggregatedInstances.json", pages(
        {**zones(us_central1_a=[
            vm("harness-fleet-a", za, "1001", "vm-a1", "RUNNING", {"env": "prod"}, guest="TRUE"),
            vm("harness-fleet-a", za, "1002", "vm-a2", "RUNNING", guest="FALSE"),
            vm("harness-fleet-a", za, "1003", "vm-a3", "RUNNING"),
        ], europe_west4_b=[]), "unreachables": ["zones/asia-east2-c"]},
        zones(europe_west4_b=[
            vm("harness-fleet-a", zb, "1004", "vm-a4", "TERMINATED", guest="true"),
            vm("harness-fleet-a", zb, "1005", "vm-a5", "RUNNING", guest="TRUE", osconfig="TRUE"),
            vm("harness-fleet-a", zb, "1006", "vm-a6", "RUNNING", {"env": "sandbox"}, guest="TRUE"),
            vm("harness-fleet-a", zb, "1007", "vm-a7", "RUNNING", guest="TRUE"),
            vm("harness-fleet-a", zb, "1008", "vm-a8", "RUNNING", guest="TRUE"),
        ]),
    ))
    write(f"{a}/compute.project.json", project_meta("TRUE", "FALSE"))
    write(f"{a}/compute.guestAttributes.{za}.vm-a1.json", guest(ok_linux))
    write(f"{a}/compute.guestAttributes.{za}.vm-a3.json", g_error(404, "notFound", "The resource 'arthur/' of type 'guest attribute namespace' was not found."))
    write(f"{a}/compute.guestAttributes.{zb}.vm-a4.json", guest(ok_small))
    write(f"{a}/compute.guestAttributes.{zb}.vm-a5.json", g_error(404, "notFound", "The resource 'arthur/' of type 'guest attribute namespace' was not found."))
    write(f"{a}/compute.guestAttributes.{zb}.vm-a7.json", g_error(400, "badRequest", "Invalid value for field 'queryPath'."))
    write(f"{a}/compute.guestAttributes.{zb}.vm-a8.json", guest({"inventory": frame(SMALL_ROWS), "status": status(STALE)}))
    b = "gcp/harness-fleet-b"
    write(f"{b}/compute.aggregatedInstances.json", pages(zones(asia_northeast1_a=[
        vm("harness-fleet-b", "asia-northeast1-a", "2001", "vm-b1", "RUNNING", guest="TRUE")])))
    write(f"{b}/compute.guestAttributes.asia-northeast1-a.vm-b1.json", guest(ok_small))

    # An organization: projects directly under it and under a folder, one deleted, one
    # refusing the listing, one without the Compute Engine API.
    rm = "gcp/resourcemanager"
    write(f"{rm}/organizations-123456789012.projects.json", pages({"projects": [
        {"name": "projects/300000000001", "projectId": "harness-org-ok", "state": "ACTIVE", "parent": "organizations/123456789012"},
        {"name": "projects/300000000002", "projectId": "harness-org-gone", "state": "DELETE_REQUESTED", "parent": "organizations/123456789012"},
    ]}))
    write(f"{rm}/organizations-123456789012.folders.json", pages({"folders": [
        {"name": "folders/555000000001", "displayName": "platform", "state": "ACTIVE", "parent": "organizations/123456789012"},
    ]}))
    write(f"{rm}/folders-555000000001.projects.json", pages(
        {"projects": [{"name": "projects/300000000003", "projectId": "harness-org-denied", "state": "ACTIVE", "parent": "folders/555000000001"}]},
        {"projects": [{"name": "projects/300000000004", "projectId": "harness-org-noapi", "state": "ACTIVE", "parent": "folders/555000000001"}]},
    ))
    write(f"{rm}/folders-555000000001.folders.json", pages({}))
    write("gcp/harness-org-ok/compute.aggregatedInstances.json", pages(zones(us_east1_b=[
        vm("harness-org-ok", "us-east1-b", "3001", "vm-org-1", "RUNNING", {"env": "prod"}, guest="TRUE"),
        vm("harness-org-ok", "us-east1-b", "3002", "vm-org-2", "RUNNING", {"env": "dev"}, guest="TRUE")])))
    write("gcp/harness-org-ok/compute.guestAttributes.us-east1-b.vm-org-1.json", guest(ok_linux))
    write("gcp/harness-org-denied/compute.aggregatedInstances.json", g_error(403, "forbidden", "Required 'compute.instances.list' permission for 'projects/harness-org-denied'"))
    write("gcp/harness-org-noapi/compute.aggregatedInstances.json", g_error(403, "accessNotConfigured", "Compute Engine API has not been used in project 300000000004 before or it is disabled."))


# --- jamf_pro -----------------------------------------------------------------------


def computer(cid, name, report, ea_values, os_name="macOS", groups=(), department=None, username=None, eas=None):
    eas = eas if eas is not None else [{"definitionId": "7", "name": "Arthur AI Discovery", "values": ea_values}]
    return {
        "id": str(cid),
        "udid": f"00000000-0000-4000-8000-{cid:012d}",
        "general": {"name": name, "managementId": f"a0000000-0000-4000-8000-{cid:012d}", "reportDate": report, "extensionAttributes": []},
        "hardware": {"model": "MacBook Pro", "serialNumber": f"C02HARNESS{cid:02d}", "extensionAttributes": []},
        "operatingSystem": {"name": os_name, "version": "26.1", "build": "25B78", "extensionAttributes": []},
        "userAndLocation": {"username": username, "department": department, "building": None, "extensionAttributes": []},
        "extensionAttributes": eas,
        "groupMemberships": [{"groupId": str(g), "groupName": "x", "smartGroup": True} for g in groups],
    }


def jamf():
    shutil.rmtree(os.path.join(HERE, "jamf"), ignore_errors=True)
    named = [
        computer(1, "mac-dana", "2026-11-30T10:00:00.123Z", [frame(MAC_ROWS)], groups=(1, 3), department="Engineering", username="dana"),
        computer(2, "mac-never", "2026-11-29T08:00:00Z", [], groups=(1,)),
        computer(3, "mac-no-cache", "2026-11-29T09:00:00Z", ["no-cache"], groups=(1,)),
        computer(4, "mac-two-eas", "2026-11-29T10:00:00Z", None, groups=(1,), eas=[
            {"definitionId": "7", "name": "Arthur AI Discovery", "values": [frame(MAC_ROWS)]},
            {"definitionId": "8", "name": "Arthur AI Discovery (old)", "values": [frame(UNDATED_MAC_ROWS)]},
        ]),
        computer(5, "mac-oversize", "2026-11-29T11:00:00Z", ["ERROR:oversize:300000"], groups=(1,)),
        computer(6, "mac-undated", "2026-11-28T07:30:00Z", [frame(UNDATED_MAC_ROWS)], groups=(1,), department="Design", username="lee"),
        computer(7, "kiosk-01", "2026-11-29T12:00:00Z", [frame(MAC_ROWS)], groups=(1, 2)),
        computer(8, "win-in-jamf", "2026-11-29T13:00:00Z", [frame(LINUX_ROWS)], os_name="Windows", groups=(1,)),
        computer(9, "mac-long-gone", "2001-01-01T00:00:00Z", [frame(MAC_ROWS)], groups=(1,)),
    ]
    # Enough Macs that never reported to page past the first hundred.
    bulk = [computer(cid, f"mac-{cid:03d}", f"2026-11-{1 + cid % 27:02d}T06:00:00Z", None, eas=[]) for cid in range(10, 106)]
    write("jamf/fleet/computers.json", {"computers": named + bulk})
    write("jamf/fleet/groups.json", [
        {"id": "1", "name": "Engineering Macs", "smartGroup": True},
        {"id": "2", "name": "Kiosks", "smartGroup": False},
        {"id": "3", "name": "All Managed", "smartGroup": True},
    ])
    write("jamf/fleet/clients.json", {"harness-client": "harness-secret"})
    write("jamf/denied/computers.json", {"computers": named[:1]})
    write("jamf/denied/groups.json", {"error": 403})
    write("jamf/denied/clients.json", {"harness-client": "harness-secret"})


if __name__ == "__main__":
    which = sys.argv[1:] or ["ec2", "gce", "jamf"]
    for name in which:
        globals()[name]()
