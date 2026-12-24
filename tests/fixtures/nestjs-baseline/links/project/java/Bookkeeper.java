package ledger;

public class Bookkeeper {
    private final Ledger ledger;

    public Bookkeeper(Ledger ledger) {
        this.ledger = ledger;
    }

    public void book(String entry) {
        ledger.append(entry);
    }

    public static Bookkeeper standard() {
        return new Bookkeeper(new FileLedger());
    }
}
