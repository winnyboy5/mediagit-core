# Basic Workflow

See [Quickstart Guide](../quickstart.md) for complete installation and setup instructions. This guide covers the core commit workflow.

## The Commit Cycle

```mermaid
flowchart LR
    A["takewhale init<br/>Initialize repo"] --> B["takewhale add files<br/>Stage changes"]
    B --> C["takewhale status<br/>Review staged"]
    C --> D{"Changes<br/>correct?"}
    D -->|No| E["takewhale reset<br/>Unstage & adjust"]
    E --> B
    D -->|Yes| F["takewhale commit<br/>Create commit"]
    F --> G["takewhale log<br/>View history"]
    G --> H["Start next cycle"]
    
    style A fill:#e3f2fd
    style F fill:#c8e6c9
    style G fill:#fff9c4
    style H fill:#f3e5f5
```

## Typical Session

```bash
# Start a session (once per repo)
takewhale init my-project
cd my-project

# Add or modify files
echo "Hello" > greeting.txt
takewhale add greeting.txt

# Check what you staged
takewhale status

# Commit your work
takewhale commit -m "Add greeting file"

# View your commits
takewhale log
```

For team collaboration using remotes, see [Working with Remote Repositories](./remote-repos.md).