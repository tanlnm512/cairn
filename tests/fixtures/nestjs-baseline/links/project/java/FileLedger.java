package ledger;

public class FileLedger implements Ledger {
    public void append(String entry) {
        flush(entry);
    }

    private void flush(String entry) {
        System.out.println(entry);
    }
}
