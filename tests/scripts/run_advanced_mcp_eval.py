import json
import subprocess
import time
import sys

def main():
    print("=" * 70)
    print("CodeGraph MCP Advanced Multi-Predicate Search & Grep Live Evaluation")
    print("Target Repository: D:\\work\\codegraph-engine (Real Production Code)")
    print("=" * 70)

    proc = subprocess.Popen(
        ["target\\debug\\codegraph-mcp.exe", "."],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        bufsize=1
    )

    def send_req(req):
        payload = json.dumps(req)
        start = time.perf_counter()
        proc.stdin.write(payload + "\n")
        proc.stdin.flush()

        # If notification, no response expected
        if "id" not in req:
            return None, 0.0

        line = proc.stdout.readline()
        elapsed_ms = (time.perf_counter() - start) * 1000.0
        if not line:
            return None, elapsed_ms
        return json.loads(line), elapsed_ms

    # 1. Initialize Handshake
    init_req = {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {"name": "ai-assistant-live-eval", "version": "2.0"}
        }
    }
    resp, dt = send_req(init_req)
    print(f"\n[1] Handshake initialized in {dt:.2f}ms")
    print(f"    Server: {resp['result']['serverInfo']['name']} v{resp['result']['serverInfo']['version']}")

    # 2. Initialized Notification
    send_req({"jsonrpc": "2.0", "method": "notifications/initialized"})

    # 3. Tool Discovery
    resp, dt = send_req({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
    tools = resp["result"]["tools"]
    print(f"\n[2] Tools Discovered ({len(tools)} tools) in {dt:.2f}ms:")
    for t in tools:
        print(f"    - {t['name']:25}: {t['description'][:65]}...")

    # 4. Regex Pattern Search: "save_.*snapshot|create_.*checkpoint"
    req_regex = {
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "search_symbols",
            "arguments": {
                "query": "save_.*snapshot|create_.*checkpoint",
                "is_regex": True
            }
        }
    }
    resp, dt = send_req(req_regex)
    data = json.loads(resp["result"]["content"][0]["text"])
    print(f"\n[3] Regex Search ('save_.*snapshot|create_.*checkpoint') in {dt:.2f}ms:")
    print(f"    Matches found: {data['total_matches']}")
    for s in data["symbols"][:5]:
        print(f"    * [{s['kind']}] {s['name']} (score: {s['relevance_score']}) -> {s.get('signature', 'N/A')}")

    # 5. Boolean OR Search: "compress OR snapshot OR checkpoint"
    req_or = {
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "search_symbols",
            "arguments": {
                "query": "compress OR snapshot OR checkpoint"
            }
        }
    }
    resp, dt = send_req(req_or)
    data = json.loads(resp["result"]["content"][0]["text"])
    print(f"\n[4] Boolean OR Search ('compress OR snapshot OR checkpoint') in {dt:.2f}ms:")
    print(f"    Matches found: {data['total_matches']}, Returned: {data['returned_matches']}")
    for s in data["symbols"][:5]:
        print(f"    * [{s['kind']}] {s['name']} (score: {s['relevance_score']})")

    # 6. Natural Language / Docstring Search: "zstandard checkpoint compression"
    req_doc = {
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {
            "name": "search_symbols",
            "arguments": {
                "query": "zstandard checkpoint",
                "search_docstrings": True
            }
        }
    }
    resp, dt = send_req(req_doc)
    data = json.loads(resp["result"]["content"][0]["text"])
    print(f"\n[5] Docstring & Natural Language Search ('zstandard checkpoint') in {dt:.2f}ms:")
    print(f"    Matches found: {data['total_matches']}")
    for s in data["symbols"][:3]:
        print(f"    * [{s['kind']}] {s['name']} (score: {s['relevance_score']})")
        if s.get("docstring"):
            print(f"      Doc: {s['docstring'][:80]}...")

    # 7. Typo-Tolerant Fuzzy Search: "StorageEngin"
    req_fuzzy = {
        "jsonrpc": "2.0",
        "id": 6,
        "method": "tools/call",
        "params": {
            "name": "search_symbols",
            "arguments": {
                "query": "StorageEngin"
            }
        }
    }
    resp, dt = send_req(req_fuzzy)
    data = json.loads(resp["result"]["content"][0]["text"])
    print(f"\n[6] Typo-Tolerant Fuzzy Search ('StorageEngin') in {dt:.2f}ms:")
    print(f"    Matches found: {data['total_matches']}")
    for s in data["symbols"][:3]:
        print(f"    * [{s['kind']}] {s['name']} (score: {s['relevance_score']})")

    # 8. Grep Source Regex Tool: "PRAGMA\\s+journal_mode"
    req_grep = {
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": "grep_source",
            "arguments": {
                "pattern": "PRAGMA\\s+journal_mode",
                "path_filter": "crates/codegraph-storage"
            }
        }
    }
    resp, dt = send_req(req_grep)
    data = json.loads(resp["result"]["content"][0]["text"])
    print(f"\n[7] Grep Source Tool ('PRAGMA\\s+journal_mode') in {dt:.2f}ms:")
    print(f"    Matches found: {data['total_matches']}")
    for m in data["matches"][:3]:
        print(f"    * {m['file_path']}:{m['line_number']} -> {m['line_content']}")

    # 9. Smart build_context with Natural Language Workflow Query
    req_bundle = {
        "jsonrpc": "2.0",
        "id": 8,
        "method": "tools/call",
        "params": {
            "name": "build_context",
            "arguments": {
                "query": "How does storage snapshot compression work?",
                "max_tokens": 3000,
                "max_depth": 2
            }
        }
    }
    resp, dt = send_req(req_bundle)
    data = json.loads(resp["result"]["content"][0]["text"])
    print(f"\n[8] Smart build_context ('How does storage snapshot compression work?') in {dt:.2f}ms:")
    print(f"    Predicate parsed: {data['predicate_type']}")
    print(f"    Tokens Budget: {data['budget']['max_tokens']}, Estimated Used: {data['budget']['estimated_tokens_used']}")
    print(f"    Level 2 Modules: {len(data['level_2_modules'])}")
    print(f"    Level 3 Symbols: {len(data['level_3_symbols'])}")
    print(f"    Level 4 Call Graph Edges: {len(data['level_4_relationships'])}")

    for sym in data["level_3_symbols"][:4]:
        print(f"    - Symbol: {sym['name']} ({sym['kind']}) in span L{sym['span']['start_line']}-L{sym['span']['end_line']}")

    # Terminate server
    proc.stdin.close()
    proc.wait()
    print("\n" + "=" * 70)
    print("LIVE EVALUATION COMPLETED SUCCESSFULLY")
    print("=" * 70)

if __name__ == "__main__":
    main()

